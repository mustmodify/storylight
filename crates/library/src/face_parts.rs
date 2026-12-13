//! Ready-made face-part masks (#937): lips, teeth, eyes, irises and face skin, from the face mesh the analysis already uses (MediaPipe Face Mesh V2:
//! 478 landmarks per face). No new model.
//!
//! The mesh is not kept by the analysis (it keeps only the eye numbers it derives), so a request runs it again, once, in its task: the picture the masks
//! see ([`crate::ai_mask::picture`], upright), YuNet for the faces, and for each wanted face the same level-eyes crop the analysis cuts
//! ([`facemesh::face_crop`], [`CropGeom`]) and Face Mesh on it. The landmarks go back through the crop's geometry to the picture.
//!
//! A part is not a raster: it is polygon components (#936), so it stays editable (its points, its feather, Amount, Invert, the local sliders):
//! - lips: the outer outline, minus the inner one (the mouth opening);
//! - teeth: the mouth opening, intersected with the bright pixels (a Luminance range), so what is dark in the mouth is left out;
//! - eyes: each eye's outline;
//! - irises: a circle round each iris's centre, as wide as its four edge points;
//! - face skin: the face oval, minus both eyes, both brows and the lips.
//!
//! One mask per face. A mask holds at most 16 components (face skin takes 6) and a photo's polygons share a pool of points (2048); [`check_room`] refuses by
//! name, before anything is written. The limits are the pipeline's (`masks::MAX_MASKS`, `MAX_COMPONENTS`, `MAX_POLYGON_POINTS`, `POLY_POOL_POINTS`), which this
//! crate does not depend on: the caller passes them in [`Limits`].

use image::RgbImage;
use serde_json::{json, Value};
use storylight_vision::facemesh::{self, FaceMesh, Mesh};
use storylight_vision::provider::{OpenOptions, Want};
use storylight_vision::yunet::YuNet;

use crate::subjects::CropGeom;

/// The groups this module makes, as `develop.mask.add` names them.
pub const GROUPS: [&str; 5] = ["lips", "teeth", "eyes", "irises", "face_skin"];

/// Is `name` one of [`GROUPS`]?
pub fn is_group(name: &str) -> bool {
    GROUPS.contains(&name)
}

/// A face whose box is narrower than this in the picture (px) is too small for the mesh to place the parts.
pub const MIN_FACE_PX: f32 = 48.0;
/// YuNet's score a face must reach.
const DETECT_SCORE: f32 = 0.6;
/// Face Mesh's own confidence that its crop holds a face.
const MESH_PRESENT: f32 = 0.5;
/// Points of the circle round an iris.
const IRIS_POINTS: usize = 16;

/// Soft edges, percent of the picture's shorter side (the polygon component's own unit). Small on the parts with a hard edge in the photo, wider on
/// the skin, which has no edge of its own.
const FEATHER_LIPS: f64 = 0.25;
const FEATHER_TEETH: f64 = 0.15;
const FEATHER_EYES: f64 = 0.15;
const FEATHER_IRISES: f64 = 0.10;
const FEATHER_SKIN: f64 = 1.0;
const FEATHER_SKIN_HOLES: f64 = 0.6;
/// Teeth: the luminance (percent) from which a pixel in the mouth opening counts, easing in over the 15 below.
const TEETH_LUMA_LO: f64 = 45.0;
const TEETH_LUMA_FEATHER: f64 = 15.0;

/// One face's part: the components of its mask, in the stored units.
#[derive(Debug, Clone, PartialEq)]
pub struct PartMask {
    /// The face's place in the photo's faces, from 1 (the biggest).
    pub face: usize,
    pub components: Vec<Value>,
}

/// Are the models the parts need on this machine? `Ok` or the reason, in the words the screen shows.
pub fn availability() -> Result<(), String> {
    let answer = availability_in(&crate::subjects::model_dirs());
    if answer.is_err() {
        crate::subjects::missing_model("a face model the parts need");
    }
    answer
}

/// [`availability`] over the folders `dirs`.
pub fn availability_in(dirs: &[std::path::PathBuf]) -> Result<(), String> {
    let has = |file: &str| dirs.iter().any(|d| d.join(file).is_file());
    if has(crate::subjects::YUNET_FILE) && has(crate::subjects::FACEMESH_FILE) {
        Ok(())
    } else {
        Err("Face-part masks need the face models, which this build doesn't have.".to_string())
    }
}

// ---- geometry (pure) ----------------------------------------------------------------------------------------------------------------------

/// The points `idx` of `mesh` as percent of the picture (`w` x `h` px), through the crop's geometry `g`.
fn loop_pct(mesh: &Mesh, idx: &[usize], g: &CropGeom, w: f32, h: f32) -> Vec<[f64; 2]> {
    idx.iter().map(|&i| pct(g, mesh.points[i][0], mesh.points[i][1], w, h)).collect()
}

/// A crop pixel as percent of the picture, held inside it.
fn pct(g: &CropGeom, u: f32, v: f32, w: f32, h: f32) -> [f64; 2] {
    let (x, y) = g.to_image(u, v);
    [(x / w * 100.0).clamp(0.0, 100.0) as f64, (y / h * 100.0).clamp(0.0, 100.0) as f64]
}

/// A circle of [`IRIS_POINTS`] round the iris whose centre is mesh point `ids[0]` and edge points `ids[1..]`, as wide as the edge points are from the centre.
fn iris_circle(mesh: &Mesh, ids: &[usize; 5], g: &CropGeom, w: f32, h: f32) -> Vec<[f64; 2]> {
    let c = mesh.points[ids[0]];
    let r = ids[1..].iter().map(|&i| ((mesh.points[i][0] - c[0]).powi(2) + (mesh.points[i][1] - c[1]).powi(2)).sqrt()).sum::<f32>() / 4.0;
    (0..IRIS_POINTS)
        .map(|k| {
            let a = k as f32 / IRIS_POINTS as f32 * std::f32::consts::TAU;
            pct(g, c[0] + r * a.cos(), c[1] + r * a.sin(), w, h)
        })
        .collect()
}

/// A polygon component.
fn polygon(op: &str, points: Vec<[f64; 2]>, feather: f64) -> Value {
    json!({ "op": op, "invert": false, "kind": "polygon", "points": points, "polygon_feather": feather })
}

/// The components of `group` for the face whose mesh is `mesh`, cut with the crop geometry `g`, in a picture of `(w, h)` px.
pub fn part_components(group: &str, mesh: &Mesh, g: &CropGeom, (w, h): (u32, u32)) -> Result<Vec<Value>, String> {
    let (w, h) = (w as f32, h as f32);
    let l = |idx: &[usize]| loop_pct(mesh, idx, g, w, h);
    Ok(match group {
        "lips" => vec![polygon("add", l(&facemesh::LIPS_OUTER), FEATHER_LIPS), polygon("subtract", l(&facemesh::LIPS_INNER), FEATHER_LIPS)],
        "teeth" => vec![
            polygon("add", l(&facemesh::LIPS_INNER), FEATHER_TEETH),
            json!({ "op": "intersect", "invert": false, "kind": "luminance", "lo": TEETH_LUMA_LO, "lo_feather": TEETH_LUMA_FEATHER, "hi": 100.0, "hi_feather": 0.0 }),
        ],
        "eyes" => vec![
            polygon("add", l(&facemesh::EYE_OUTLINE_VIEWER_LEFT), FEATHER_EYES),
            polygon("add", l(&facemesh::EYE_OUTLINE_VIEWER_RIGHT), FEATHER_EYES),
        ],
        "irises" => vec![
            polygon("add", iris_circle(mesh, &facemesh::IRIS_VIEWER_LEFT_POINTS, g, w, h), FEATHER_IRISES),
            polygon("add", iris_circle(mesh, &facemesh::IRIS_VIEWER_RIGHT_POINTS, g, w, h), FEATHER_IRISES),
        ],
        "face_skin" => vec![
            polygon("add", l(&facemesh::FACE_OVAL), FEATHER_SKIN),
            polygon("subtract", l(&facemesh::EYE_OUTLINE_VIEWER_LEFT), FEATHER_SKIN_HOLES),
            polygon("subtract", l(&facemesh::EYE_OUTLINE_VIEWER_RIGHT), FEATHER_SKIN_HOLES),
            polygon("subtract", l(&facemesh::BROW_VIEWER_LEFT), FEATHER_SKIN_HOLES),
            polygon("subtract", l(&facemesh::BROW_VIEWER_RIGHT), FEATHER_SKIN_HOLES),
            polygon("subtract", l(&facemesh::LIPS_OUTER), FEATHER_SKIN_HOLES),
        ],
        other => return Err(format!("no face part called {other:?}; the parts are {}", GROUPS.join(", "))),
    })
}

/// The mask a face's part is, as the photo's edit holds it: a plain mask of polygon components (no group, no raster).
pub fn mask_json(id: &str, name: &str, components: &[Value]) -> Value {
    json!({
        "id": id,
        "name": name,
        "group": "",
        "sky_mode": "",
        "rasters": {},
        "invert": false,
        "amount": 100,
        "components": components,
        "local": {}
    })
}

/// A mask's name for its part and face (Tech Lead 3890): "Lips" for the first face, "Lips 2" for the second.
pub fn default_name(group: &str, face: usize) -> String {
    let word = base_name(group);
    if face > 1 {
        format!("{word} {face}")
    } else {
        word
    }
}

/// The part's own word, before a face number.
pub fn base_name(group: &str) -> String {
    match group {
        "face_skin" => "Face skin".to_string(),
        // Lightroom's phrase (Tech Lead 3890); a placeholder until JW rules on the words (store 240)
        "irises" => "Iris and pupil".to_string(),
        g => {
            let mut cs = g.chars();
            cs.next().map(|f| f.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default()
        }
    }
}

/// The points of the polygon components of `masks` (an edit's masks as JSON), all together: what the photo's pool holds already.
pub fn pool_points(masks: &[Value]) -> usize {
    masks
        .iter()
        .flat_map(|m| m.get("components").and_then(Value::as_array).into_iter().flatten())
        .filter(|c| c.get("kind").and_then(Value::as_str) == Some("polygon"))
        .map(|c| c.get("points").and_then(Value::as_array).map_or(0, Vec::len))
        .sum()
}

/// What a photo's edit may hold (the pipeline's limits, passed in by the caller).
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Masks in a photo.
    pub masks: usize,
    /// Components in a mask.
    pub components: usize,
    /// Points in one polygon.
    pub polygon_points: usize,
    /// Points in all of a photo's polygons together.
    pub pool_points: usize,
}

/// Does the photo have room for `new` beside its `existing` masks? Refuses by name, before anything is written: the masks a photo may have, the
/// components a mask may have, the points one polygon may have and the pool all of a photo's polygons share.
pub fn check_room(existing: &[Value], new: &[PartMask], limits: Limits) -> Result<(), String> {
    let Limits { masks: max_masks, components: max_components, polygon_points: max_points, pool_points: pool } = limits;
    if existing.len() + new.len() > max_masks {
        return Err(format!("Not made: a photo has at most {max_masks} masks and this adds {} to its {}; delete some first.", new.len(), existing.len()));
    }
    for p in new {
        if p.components.len() > max_components {
            return Err(format!("Not made: a mask has at most {max_components} components."));
        }
        if p.components.iter().any(|c| c.get("points").and_then(Value::as_array).map_or(0, Vec::len) > max_points) {
            return Err(format!("Not made: a polygon has at most {max_points} points."));
        }
    }
    let added: usize = new.iter().map(|p| pool_points(&[json!({ "components": p.components })])).sum();
    let have = pool_points(existing);
    if have + added > pool {
        return Err(format!(
            "Not made: the photo's polygons may have {pool} points all together; it has {have} and this adds {added}. Delete a polygon mask first, or make the part of fewer faces (face: 1 is the biggest)."
        ));
    }
    Ok(())
}

// ---- the faces ----------------------------------------------------------------------------------------------------------------------------

/// Where Face Mesh's crop of a detected face sits in `picture`, cut as the analysis cuts it (`subjects::eye_crop`): centred on the box, a square of
/// [`facemesh::CROP_SCALE`] times its longer side, turned so the line from the subject's right eye to their left is level.
fn crop_geom(d: &storylight_vision::geom::Detection) -> Option<CropGeom> {
    let lm = d.landmarks?;
    let (cx, cy) = ((d.bbox.x1 + d.bbox.x2) / 2.0, (d.bbox.y1 + d.bbox.y2) / 2.0);
    let size = d.bbox.width().max(d.bbox.height()) * facemesh::CROP_SCALE;
    let angle = (lm[1].1 - lm[0].1).atan2(lm[1].0 - lm[0].0);
    Some(CropGeom { cx, cy, size, angle })
}

/// The mesh of the face detected as `d` in `picture`.
fn mesh_of(session: &mut FaceMesh, picture: &RgbImage, d: &storylight_vision::geom::Detection) -> Option<(Mesh, CropGeom)> {
    let g = crop_geom(d)?;
    let crop = facemesh::face_crop(picture, g.cx, g.cy, g.size, g.angle);
    let (mesh, _) = session.run(&crop).ok()?;
    (mesh.face >= MESH_PRESENT && mesh.points.len() >= 478).then_some((mesh, g))
}

/// The parts of `group` for the faces of the photo at `path`: every face (the biggest first), or just `face` (1-based). A face too small or whose mesh
/// is not confident is left out; no face at all is an error that says so.
pub fn make(path: &str, group: &str, face: Option<usize>) -> Result<Vec<PartMask>, String> {
    if !is_group(group) {
        return Err(format!("no face part called {group:?}; the parts are {}", GROUPS.join(", ")));
    }
    availability()?;
    let picture = crate::ai_mask::picture(path)?;
    let yunet = crate::subjects::models_dir_for(crate::subjects::YUNET_FILE)?.join(crate::subjects::YUNET_FILE);
    let meshfile = crate::subjects::models_dir_for(crate::subjects::FACEMESH_FILE)?.join(crate::subjects::FACEMESH_FILE);
    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Vec<PartMask>, String> {
        let mut detector = YuNet::open(&yunet, Want::from_env(), OpenOptions::default(), 640).map_err(|e| e.to_string())?;
        let mut session = FaceMesh::open(&meshfile, Want::from_env(), OpenOptions { intra_threads: 1, ..Default::default() }).map_err(|e| e.to_string())?;
        let mut dets = detector.detect(&picture, DETECT_SCORE).map_err(|e| e.to_string())?.dets;
        dets.sort_by(|a, b| b.bbox.area().total_cmp(&a.bbox.area()));
        let mut out = Vec::new();
        for (i, d) in dets.iter().enumerate() {
            let number = i + 1;
            if face.is_some_and(|f| f != number) {
                continue;
            }
            if d.bbox.width().max(d.bbox.height()) < MIN_FACE_PX {
                continue;
            }
            let Some((mesh, g)) = mesh_of(&mut session, &picture, d) else { continue };
            out.push(PartMask { face: number, components: part_components(group, &mesh, &g, (picture.width(), picture.height()))? });
        }
        if out.is_empty() {
            return Err(match face {
                Some(f) => format!("Not made: face {f} was not found in this photo ({} faces found).", dets.len()),
                None => "Not made: no face was found in this photo.".to_string(),
            });
        }
        Ok(out)
    }));
    found.unwrap_or_else(|_| Err("the face model crashed on this photo".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mesh of 478 points whose every contour is a distinct ellipse (centre `c`, radii in crop px), so what a part builds can be told by place.
    fn put(mesh: &mut Mesh, idx: &[usize], c: (f32, f32), r: (f32, f32)) {
        for (k, &i) in idx.iter().enumerate() {
            let a = k as f32 / idx.len() as f32 * std::f32::consts::TAU;
            mesh.points[i] = [c.0 + r.0 * a.cos(), c.1 + r.1 * a.sin(), 0.0];
        }
    }

    fn synthetic() -> Mesh {
        let mut m = Mesh { points: vec![[0.0; 3]; 478], face: 1.0 };
        put(&mut m, &facemesh::FACE_OVAL, (128.0, 128.0), (80.0, 100.0));
        put(&mut m, &facemesh::LIPS_OUTER, (128.0, 180.0), (30.0, 14.0));
        put(&mut m, &facemesh::LIPS_INNER, (128.0, 180.0), (20.0, 5.0));
        put(&mut m, &facemesh::EYE_OUTLINE_VIEWER_LEFT, (90.0, 110.0), (14.0, 6.0));
        put(&mut m, &facemesh::EYE_OUTLINE_VIEWER_RIGHT, (166.0, 110.0), (14.0, 6.0));
        put(&mut m, &facemesh::BROW_VIEWER_LEFT, (90.0, 90.0), (16.0, 3.0));
        put(&mut m, &facemesh::BROW_VIEWER_RIGHT, (166.0, 90.0), (16.0, 3.0));
        // irises: centre then right, up, left, down at radius 6
        for (ids, cx) in [(facemesh::IRIS_VIEWER_LEFT_POINTS, 90.0f32), (facemesh::IRIS_VIEWER_RIGHT_POINTS, 166.0)] {
            m.points[ids[0]] = [cx, 110.0, 0.0];
            for (k, (dx, dy)) in [(6.0, 0.0), (0.0, -6.0), (-6.0, 0.0), (0.0, 6.0)].into_iter().enumerate() {
                m.points[ids[k + 1]] = [cx + dx, 110.0 + dy, 0.0];
            }
        }
        m
    }

    /// A crop of one pixel to one pixel (size = SIDE), level, whose centre is (500, 400) in a 1000 x 800 picture: crop pixel (u, v) is picture pixel (u + 372, v + 272).
    const GEOM: CropGeom = CropGeom { cx: 500.0, cy: 400.0, size: facemesh::SIDE as f32, angle: 0.0 };
    const PIC: (u32, u32) = (1000, 800);

    fn pts(c: &Value) -> Vec<[f64; 2]> {
        serde_json::from_value(c["points"].clone()).unwrap()
    }

    #[test]
    fn the_outline_loops_are_whole_and_inside_the_mesh() {
        for (name, l) in [
            ("lips outer", &facemesh::LIPS_OUTER[..]),
            ("lips inner", &facemesh::LIPS_INNER[..]),
            ("eye left", &facemesh::EYE_OUTLINE_VIEWER_LEFT[..]),
            ("eye right", &facemesh::EYE_OUTLINE_VIEWER_RIGHT[..]),
            ("brow left", &facemesh::BROW_VIEWER_LEFT[..]),
            ("brow right", &facemesh::BROW_VIEWER_RIGHT[..]),
            ("oval", &facemesh::FACE_OVAL[..]),
        ] {
            let mut sorted = l.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), l.len(), "{name}: no point twice");
            assert!(l.iter().all(|&i| i < 468), "{name}: face points, not iris points");
        }
        let irises = facemesh::IRIS_VIEWER_LEFT_POINTS.iter().chain(&facemesh::IRIS_VIEWER_RIGHT_POINTS).copied().collect::<Vec<_>>();
        assert_eq!(irises, (468..478).collect::<Vec<_>>(), "the ten iris points, left eye then right");
        assert_eq!((facemesh::IRIS_VIEWER_LEFT, facemesh::IRIS_VIEWER_RIGHT), (468, 473));
    }

    #[test]
    fn each_part_is_its_polygons_with_the_ops_that_make_it() {
        let m = synthetic();
        let ops = |g: &str| part_components(g, &m, &GEOM, PIC).unwrap().iter().map(|c| format!("{}:{}", c["op"].as_str().unwrap(), c["kind"].as_str().unwrap())).collect::<Vec<_>>();
        assert_eq!(ops("lips"), ["add:polygon", "subtract:polygon"], "the outer outline minus the mouth opening");
        assert_eq!(ops("teeth"), ["add:polygon", "intersect:luminance"], "the mouth opening, bright pixels only");
        assert_eq!(ops("eyes"), ["add:polygon", "add:polygon"]);
        assert_eq!(ops("irises"), ["add:polygon", "add:polygon"]);
        assert_eq!(ops("face_skin"), ["add:polygon", "subtract:polygon", "subtract:polygon", "subtract:polygon", "subtract:polygon", "subtract:polygon"]);
        assert!(part_components("hair", &m, &GEOM, PIC).unwrap_err().contains("lips, teeth, eyes, irises, face_skin"));
    }

    #[test]
    fn the_landmarks_land_where_the_crops_geometry_puts_them() {
        let m = synthetic();
        let lips = part_components("lips", &m, &GEOM, PIC).unwrap();
        // the inner outline's first point is on the +x axis of its ellipse: crop (148, 180) = picture (520, 452) = (52 %, 56.5 %)
        let inner = pts(&lips[1]);
        assert_eq!(inner.len(), 20);
        assert!((inner[0][0] - 52.0).abs() < 1e-4 && (inner[0][1] - 56.5).abs() < 1e-4, "{:?}", inner[0]);
        // turned a quarter (the crop's +x runs down the picture): the crop's offset from its centre (20, 52) becomes (-52, 20) in the picture
        let turned = CropGeom { angle: std::f32::consts::FRAC_PI_2, ..GEOM };
        let inner = pts(&part_components("lips", &m, &turned, PIC).unwrap()[1]);
        assert!((inner[0][0] - (500.0 - 52.0) / 10.0).abs() < 1e-3 && (inner[0][1] - (400.0 + 20.0) / 8.0).abs() < 1e-3, "{:?}", inner[0]);
        // a crop twice as big in the picture puts every offset twice as far from its centre
        let big = CropGeom { size: facemesh::SIDE as f32 * 2.0, ..GEOM };
        let inner = pts(&part_components("lips", &m, &big, PIC).unwrap()[1]);
        assert!((inner[0][0] - (500.0 + 40.0) / 10.0).abs() < 1e-3 && (inner[0][1] - (400.0 + 104.0) / 8.0).abs() < 1e-3, "{:?}", inner[0]);
        // a point outside the picture is held on its edge
        let edge = CropGeom { cx: 5.0, cy: 5.0, ..GEOM };
        assert!(pts(&part_components("lips", &m, &edge, PIC).unwrap()[0]).iter().all(|p| (0.0..=100.0).contains(&p[0]) && (0.0..=100.0).contains(&p[1])));
    }

    #[test]
    fn an_iris_is_a_circle_round_its_centre_as_wide_as_its_edge_points() {
        let m = synthetic();
        let irises = part_components("irises", &m, &GEOM, PIC).unwrap();
        let left = pts(&irises[0]);
        assert_eq!(left.len(), IRIS_POINTS);
        // centre crop (90, 110) = picture (462, 382) = (46.2 %, 47.75 %); radius 6 px = 0.6 % across, 0.75 % down
        for p in &left {
            let (dx, dy) = ((p[0] - 46.2) / 0.6, (p[1] - 47.75) / 0.75);
            assert!((dx * dx + dy * dy - 1.0).abs() < 1e-3, "{p:?} is on the circle");
        }
    }

    #[test]
    fn a_part_makes_a_plain_mask_of_polygons_with_a_feather() {
        let m = synthetic();
        let comps = part_components("lips", &m, &GEOM, PIC).unwrap();
        assert!(comps.iter().all(|c| c["polygon_feather"].as_f64().is_some_and(|f| f > 0.0)), "every polygon is soft at the edge");
        let mask = mask_json("face-lips-1-x", "Lips", &comps);
        assert_eq!((mask["id"].as_str(), mask["name"].as_str(), mask["group"].as_str(), mask["amount"].as_i64()), (Some("face-lips-1-x"), Some("Lips"), Some(""), Some(100)));
        assert_eq!(mask["rasters"], json!({}));
        assert_eq!((default_name("lips", 1), default_name("lips", 2), default_name("face_skin", 1)), ("Lips".to_string(), "Lips 2".to_string(), "Face skin".to_string()));
        assert_eq!(default_name("irises", 1), "Iris and pupil", "Lightroom's phrase, until JW rules");
    }

    const LIMITS: Limits = Limits { masks: 16, components: 16, polygon_points: 256, pool_points: 2048 };

    #[test]
    fn a_photo_without_room_is_refused_by_name_before_anything_is_written() {
        let m = synthetic();
        let one = PartMask { face: 1, components: part_components("face_skin", &m, &GEOM, PIC).unwrap() };
        assert_eq!(pool_points(&[json!({ "components": one.components })]), 36 + 16 + 16 + 10 + 10 + 20, "face skin: the oval and five holes");
        assert!(check_room(&[], &[one.clone()], LIMITS).is_ok());
        // masks: 15 held, 2 new
        let full: Vec<Value> = (0..15).map(|i| json!({ "id": format!("m{i}"), "components": [] })).collect();
        let err = check_room(&full, &[one.clone(), one.clone()], LIMITS).unwrap_err();
        assert!(err.contains("at most 16 masks"), "{err}");
        // the pool: a photo that holds 1,980 points of polygons already
        let poly = json!({ "kind": "polygon", "points": vec![[1.0, 1.0]; 220] });
        let heavy = json!({ "id": "h", "components": vec![poly; 9] });
        let err = check_room(&[heavy], &[one.clone()], LIMITS).unwrap_err();
        assert!(err.contains("2048 points") && err.contains("it has 1980") && err.contains("adds 108"), "{err}");
        // a mask of too many components
        let wide = PartMask { face: 1, components: vec![json!({ "op": "add" }); 17] };
        assert!(check_room(&[], &[wide], LIMITS).unwrap_err().contains("at most 16 components"));
    }

    #[test]
    fn the_models_are_named_when_they_are_missing() {
        assert!(availability_in(&[]).unwrap_err().contains("face models"));
    }

    /// Even-odd point in polygon (percent coordinates).
    fn inside(poly: &[[f64; 2]], p: [f64; 2]) -> bool {
        let mut c = false;
        let mut j = poly.len() - 1;
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[j]);
            if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
                c = !c;
            }
            j = i;
        }
        c
    }

    /// With the face models on this machine and raws of E:\random (JW's play set, never his library): `STORYLIGHT_FACE_PHOTOS` is a `;`-separated list. For each
    /// photo that has a face, prints numbers only (faces, points per part, where the lips' ring and mouth opening fall), and the first two with faces end it.
    /// Not run by default: `cargo test -p storylight-library real_faces -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the face models and raws from E:\\random"]
    fn real_faces_give_simple_polygons_in_the_right_places() {
        let Some(list) = std::env::var_os("STORYLIGHT_FACE_PHOTOS") else { return };
        let mut with_faces = 0;
        for path in list.to_string_lossy().split(';').filter(|s| !s.is_empty()) {
            let lips = match make(path, "lips", None) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("FACE {path}: {e}");
                    continue;
                }
            };
            with_faces += 1;
            eprintln!("FACE {path}: {} face(s)", lips.len());
            for group in GROUPS {
                let made = make(path, group, None).unwrap();
                for p in &made {
                    let polys: Vec<usize> = p.components.iter().filter(|c| c["kind"] == "polygon").map(|c| pts(c).len()).collect();
                    assert!(polys.iter().all(|&n| (3..=256).contains(&n)), "{group}: {polys:?}");
                    eprintln!("  face {} {group}: {} components, polygon points {polys:?}", p.face, p.components.len());
                }
            }
            for p in &lips {
                let (outer, inner) = (pts(&p.components[0]), pts(&p.components[1]));
                let c = inner.iter().fold([0.0, 0.0], |a, q| [a[0] + q[0] / inner.len() as f64, a[1] + q[1] / inner.len() as f64]);
                // the ring: halfway between the top of the outer outline (landmark 0) and the top of the opening (landmark 13), both index 15 of their loops
                let ring = [(outer[15][0] + inner[15][0]) / 2.0, (outer[15][1] + inner[15][1]) / 2.0];
                let far = [c[0], (c[1] + 30.0).min(99.0)];
                eprintln!(
                    "  face {} lips: opening centre ({:.1}, {:.1}) in outer {} in inner {} -> alpha {}; ring point in outer {} in inner {} -> alpha {}; 30 % below: in outer {}",
                    p.face,
                    c[0],
                    c[1],
                    inside(&outer, c),
                    inside(&inner, c),
                    u8::from(inside(&outer, c) && !inside(&inner, c)),
                    inside(&outer, ring),
                    inside(&inner, ring),
                    u8::from(inside(&outer, ring) && !inside(&inner, ring)),
                    inside(&outer, far)
                );
            }
            if with_faces >= 2 {
                break;
            }
        }
        assert!(with_faces > 0, "no face in any of the photos given");
    }
}

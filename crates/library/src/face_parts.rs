//! Ready-made face-part masks (#937): the lips, teeth, eyes, irises and face skin of each face, as polygons cut from the 478-point face
//! mesh (the model that already reads the eyes; no new model). A group is a list of pieces, each a polygon that is added to the mask or
//! subtracted from it; the pieces' points are fractions of the upright frame. The app stores them as polygon components (#936), so they
//! are editable and follow the mask limits.
//!
//! The landmark numbers are MediaPipe's face mesh topology: the outer and inner outlines of the lips, the ring of each eye and brow,
//! the face oval, and the iris centres (468, 473) with four ring points each (469..472, 474..477).

/// What the app names, in the order the Develop menu lists them.
pub const GROUPS: [&str; 5] = ["lips", "teeth", "eyes", "irises", "face_skin"];

/// The outer outline of the lips, in order around the mouth.
pub const LIPS_OUTER: [usize; 20] = [61, 146, 91, 181, 84, 17, 314, 405, 321, 375, 291, 409, 270, 269, 267, 0, 37, 39, 40, 185];
/// The inner outline: the mouth opening.
pub const LIPS_INNER: [usize; 20] = [78, 95, 88, 178, 87, 14, 317, 402, 318, 324, 308, 415, 310, 311, 312, 13, 82, 81, 80, 191];
/// The eye on the left of a level face, then the one on the right (as the viewer sees them): the lids' ring.
pub const EYE_RING_VIEWER_LEFT: [usize; 16] = [33, 7, 163, 144, 145, 153, 154, 155, 133, 173, 157, 158, 159, 160, 161, 246];
pub const EYE_RING_VIEWER_RIGHT: [usize; 16] = [362, 382, 381, 380, 374, 373, 390, 249, 263, 466, 388, 387, 386, 385, 384, 398];
/// The brows (the left one of the viewer, then the right), as a ring: the lower edge, then back along the upper.
pub const BROW_VIEWER_LEFT: [usize; 10] = [70, 63, 105, 66, 107, 55, 65, 52, 53, 46];
pub const BROW_VIEWER_RIGHT: [usize; 10] = [336, 296, 334, 293, 300, 276, 283, 282, 295, 285];
/// The face oval, in order around the face.
pub const FACE_OVAL: [usize; 36] = [
    10, 338, 297, 332, 284, 251, 389, 356, 454, 323, 361, 288, 397, 365, 379, 378, 400, 377, 152, 148, 176, 149, 150, 136, 172, 58, 132, 93, 234, 127, 162, 21, 54, 103, 67, 109,
];
/// An iris: its centre, then its four ring points.
pub const IRIS_VIEWER_LEFT: [usize; 5] = [468, 469, 470, 471, 472];
pub const IRIS_VIEWER_RIGHT: [usize; 5] = [473, 474, 475, 476, 477];

/// The landmarks in the mesh: 468 face points and the two irises.
pub const MESH_POINTS: usize = 478;

/// How a piece joins the mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    Add,
    Subtract,
}

/// One polygon of a group, with how it joins and the soft edge it takes (a fraction of the picture's shorter side).
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub join: Join,
    pub points: Vec<[f32; 2]>,
    pub feather: f32,
}

/// Whether `group` is a face part.
pub fn is_group(group: &str) -> bool {
    GROUPS.contains(&group)
}

/// The words the Develop menu and a mask's name use.
pub fn label(group: &str) -> &'static str {
    match group {
        "lips" => "Lips",
        "teeth" => "Teeth",
        "eyes" => "Eyes",
        "irises" => "Irises",
        _ => "Face skin",
    }
}

fn ring(mesh: &[[f32; 2]], ids: &[usize]) -> Vec<[f32; 2]> {
    ids.iter().map(|&i| mesh[i]).collect()
}

/// A circle for an iris: the mean distance of its four ring points from its centre, in 16 steps (the four points alone make a diamond).
fn iris(mesh: &[[f32; 2]], ids: &[usize; 5], aspect: f32) -> Vec<[f32; 2]> {
    let c = mesh[ids[0]];
    // distances in a square space (x scaled by the picture's aspect), so the circle is round on the photo
    let r = ids[1..]
        .iter()
        .map(|&i| (((mesh[i][0] - c[0]) * aspect).powi(2) + (mesh[i][1] - c[1]).powi(2)).sqrt())
        .sum::<f32>()
        / 4.0;
    (0..16)
        .map(|k| {
            let t = k as f32 / 16.0 * std::f32::consts::TAU;
            [c[0] + r * t.cos() / aspect, c[1] + r * t.sin()]
        })
        .collect()
}

/// The pieces of `group` for one face, from its mesh points (`mesh`: the 478 landmarks as fractions of the upright frame; `aspect` the
/// frame's width over its height). Lips are the outer outline minus the mouth opening; teeth the mouth opening (the app intersects it with
/// the bright, grey pixels); eyes each eye's lid ring; irises a circle on each; face skin the oval minus both eyes, both brows and the lips.
pub fn pieces(group: &str, mesh: &[[f32; 2]], aspect: f32) -> Result<Vec<Piece>, String> {
    if mesh.len() < MESH_POINTS {
        return Err(format!("the face mesh has {} points, not {MESH_POINTS}", mesh.len()));
    }
    let add = |points: Vec<[f32; 2]>, feather: f32| Piece { join: Join::Add, points, feather };
    let sub = |points: Vec<[f32; 2]>, feather: f32| Piece { join: Join::Subtract, points, feather };
    Ok(match group {
        "lips" => vec![add(ring(mesh, &LIPS_OUTER), 0.004), sub(ring(mesh, &LIPS_INNER), 0.003)],
        "teeth" => vec![add(ring(mesh, &LIPS_INNER), 0.003)],
        "eyes" => vec![add(ring(mesh, &EYE_RING_VIEWER_LEFT), 0.003), add(ring(mesh, &EYE_RING_VIEWER_RIGHT), 0.003)],
        "irises" => vec![add(iris(mesh, &IRIS_VIEWER_LEFT, aspect), 0.002), add(iris(mesh, &IRIS_VIEWER_RIGHT, aspect), 0.002)],
        "face_skin" => vec![
            add(ring(mesh, &FACE_OVAL), 0.01),
            sub(ring(mesh, &EYE_RING_VIEWER_LEFT), 0.004),
            sub(ring(mesh, &EYE_RING_VIEWER_RIGHT), 0.004),
            sub(ring(mesh, &BROW_VIEWER_LEFT), 0.004),
            sub(ring(mesh, &BROW_VIEWER_RIGHT), 0.004),
            sub(ring(mesh, &LIPS_OUTER), 0.004),
        ],
        other => return Err(format!("no face part called {other:?}; the parts are {}", GROUPS.join(", "))),
    })
}

/// The pieces of `group` for the faces of the photo at `path`, one list per face, largest face first. `face` (1 is the largest) picks one
/// face; `None` takes every face. Decodes the stored preview and runs the face model and Face Mesh (seconds): call it from a task.
pub fn make(path: &str, group: &str, face: Option<usize>) -> Result<Vec<Vec<Piece>>, String> {
    if !is_group(group) {
        return Err(format!("no face part called {group:?}; the parts are {}", GROUPS.join(", ")));
    }
    let canon = storylight_ingest::pathkey::from_path(std::path::Path::new(path));
    let rgb = crate::guarded_decode(&canon, crate::preview_full_rgb_inner).ok_or_else(|| format!("{path} could not be decoded"))?;
    let o = storylight_ingest::orientation_of(std::path::Path::new(&canon));
    let (w, h) = if matches!(o, 5..=8) { (rgb.height(), rgb.width()) } else { (rgb.width(), rgb.height()) };
    let aspect = w as f32 / h.max(1) as f32;
    let meshes = crate::subjects::face_meshes(&canon, &rgb)?;
    let chosen: Vec<&Vec<[f32; 2]>> = match face {
        None => meshes.iter().collect(),
        Some(n) => vec![n.checked_sub(1).and_then(|i| meshes.get(i)).ok_or_else(|| format!("face {n} is not there: the photo has {} face(s), numbered from 1, largest first", meshes.len()))?],
    };
    chosen.into_iter().map(|m| pieces(group, m, aspect)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mesh with every landmark at the origin, then the ones a group reads placed so each ring is a known circle.
    fn mesh_with(ids: &[usize], centre: [f32; 2], r: f32) -> Vec<[f32; 2]> {
        let mut m = vec![[0.0f32; 2]; MESH_POINTS];
        for (k, &i) in ids.iter().enumerate() {
            let t = k as f32 / ids.len() as f32 * std::f32::consts::TAU;
            m[i] = [centre[0] + r * t.cos(), centre[1] + r * t.sin()];
        }
        m
    }

    #[test]
    fn every_index_is_a_mesh_point_and_no_ring_repeats_one() {
        let rings: [&[usize]; 7] = [&LIPS_OUTER, &LIPS_INNER, &EYE_RING_VIEWER_LEFT, &EYE_RING_VIEWER_RIGHT, &BROW_VIEWER_LEFT, &BROW_VIEWER_RIGHT, &FACE_OVAL];
        for r in rings {
            assert!(r.iter().all(|&i| i < 468), "face points only");
            let mut s = r.to_vec();
            s.sort_unstable();
            s.dedup();
            assert_eq!(s.len(), r.len(), "no repeated point in {r:?}");
        }
        assert!(IRIS_VIEWER_LEFT.iter().chain(&IRIS_VIEWER_RIGHT).all(|&i| (468..478).contains(&i)));
    }

    #[test]
    fn lips_are_the_outer_outline_minus_the_opening_and_teeth_are_the_opening() {
        let mut m = mesh_with(&LIPS_OUTER, [0.5, 0.7], 0.1);
        for (k, &i) in LIPS_INNER.iter().enumerate() {
            let t = k as f32 / 20.0 * std::f32::consts::TAU;
            m[i] = [0.5 + 0.04 * t.cos(), 0.7 + 0.04 * t.sin()];
        }
        let lips = pieces("lips", &m, 1.5).unwrap();
        assert_eq!((lips.len(), lips[0].join, lips[1].join), (2, Join::Add, Join::Subtract));
        assert_eq!(lips[0].points.len(), 20);
        let teeth = pieces("teeth", &m, 1.5).unwrap();
        assert_eq!(teeth.len(), 1);
        assert_eq!(teeth[0].points, lips[1].points, "teeth are the mouth opening");
    }

    #[test]
    fn face_skin_is_the_oval_minus_eyes_brows_and_lips_and_irises_are_round() {
        let m = mesh_with(&FACE_OVAL, [0.5, 0.5], 0.3);
        let skin = pieces("face_skin", &m, 1.0).unwrap();
        assert_eq!(skin.len(), 6);
        assert_eq!(skin.iter().filter(|p| p.join == Join::Add).count(), 1);
        assert_eq!(skin.iter().filter(|p| p.join == Join::Subtract).count(), 5);
        let mut e = vec![[0.0f32; 2]; MESH_POINTS];
        e[468] = [0.3, 0.4];
        for (k, i) in (469..473).enumerate() {
            let t = k as f32 * std::f32::consts::FRAC_PI_2;
            e[i] = [0.3 + 0.02 * t.cos() / 1.5, 0.4 + 0.02 * t.sin()];
        }
        let ir = pieces("irises", &e, 1.5).unwrap();
        let p = &ir[0].points;
        assert_eq!(p.len(), 16);
        for q in p {
            let d = (((q[0] - 0.3) * 1.5).powi(2) + (q[1] - 0.4).powi(2)).sqrt();
            assert!((d - 0.02).abs() < 1e-5, "round on the photo: {d}");
        }
        assert!(pieces("hair", &m, 1.0).unwrap_err().contains("lips"));
        assert!(pieces("lips", &m[..100], 1.0).is_err());
    }
}

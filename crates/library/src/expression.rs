//! What a face is doing: its expression (#788 F1) and where it looks (F2), read from the Face Mesh and Blendshape
//! numbers the eye pass already computes. Only numbers are stored in the analysis record ([`Expression`], [`LookData`]);
//! the words ([`expression_words`], [`gaze_call`]) are worked out when they are shown or searched, so a threshold can
//! change without measuring every photo again.

use serde::{Deserialize, Serialize};

use crate::rubric::face::{eyes_shut, MIN_MESH_FACE};
use crate::subjects::Eyes;

/// Blendshape coefficients for the expression, each 0..1 (MediaPipe's names). "Left" and "right" are the
/// coefficients' own, the viewer's left eye first as in [`Eyes`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Expression {
    /// `mouthSmileLeft`, `mouthSmileRight`.
    pub smile: [f32; 2],
    /// `jawOpen`.
    pub mouth_open: f32,
    /// `eyeSquintLeft`, `eyeSquintRight`.
    pub squint: [f32; 2],
    /// `browInnerUp`, `browOuterUpLeft`, `browOuterUpRight`.
    pub brows: [f32; 3],
}

/// One eye's landmarks as Face Mesh gave them, in the crop's pixels (x, y; the crop is turned so the eyes are level).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EyeLm {
    /// The two corners, the viewer's left one first (outer then inner for the viewer's left eye, inner then outer for
    /// the right).
    pub corners: [[f32; 2]; 2],
    /// The middle of the three upper-lid points and of the three lower-lid points.
    pub upper: [f32; 2],
    pub lower: [f32; 2],
    /// The iris centre.
    pub iris: [f32; 2],
}

/// The raw material for where a face looks (#788, Tech Lead 1895): stored as measured, so the rule that turns it into a
/// gaze can change without measuring every photo again (a rules bump re-reads the whole catalog, preview decode and
/// all). [`gaze_of`] works the numbers out on read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LookData {
    /// The viewer's left eye first.
    pub eyes: [EyeLm; 2],
    /// The cheek edges (landmarks 234 and 454, viewer's left first): x and the mesh's relative depth z, whose
    /// difference gives the head's turn.
    pub cheeks: [[f32; 2]; 2],
    /// MediaPipe's `eyeLookIn` left, right; `eyeLookOut` left, right; `eyeLookUp` left, right; `eyeLookDown` left,
    /// right, each 0..1.
    pub blend: [f32; 8],
}

/// Where the eyes point, worked out from a [`LookData`] on read.
#[derive(Clone, Debug, PartialEq)]
pub struct Gaze {
    /// Head yaw, degrees: positive with the face turned towards the viewer's right.
    pub yaw: f32,
    /// Each iris's distance from the middle of its eye's corners, along the line through them, over the eye's width:
    /// positive towards the viewer's right, about 0 for an eye looking straight ahead; the viewer's left eye first.
    pub across: [f32; 2],
    /// Each iris's distance across that line (positive down), over the eye's width. The corners do not move with the
    /// lids, which the first version measured against; lowered lids then read as looking at the camera.
    pub down: [f32; 2],
    /// MediaPipe's own reading, a second opinion: (across, down), each -1..1, positive to the viewer's right and
    /// down, the two eyes averaged.
    pub blend: [f32; 2],
}

/// A coefficient at least this strong counts as the thing it names. First values, set by eye on MediaPipe's own
/// examples (a broad smile reads 0.6-0.9, a neutral face under 0.1); the numbers are stored, so these can move.
pub const SMILE: f32 = 0.45;
pub const MOUTH_OPEN: f32 = 0.30;
pub const SQUINT: f32 = 0.50;
pub const BROWS_UP: f32 = 0.50;
/// A smile with the mouth open at least this far is a laugh.
pub const LAUGH_OPEN: f32 = 0.25;

/// The words for a face's expression, strongest first, `["neutral"]` when none is strong. "eyes closed" is
/// [`eyes_shut`], the rule the `eyes-closed` issue uses too.
pub fn expression_words(e: &Eyes) -> Vec<&'static str> {
    let Some(x) = &e.expression else { return Vec::new() };
    let mut out = Vec::new();
    let smile = (x.smile[0] + x.smile[1]) / 2.0;
    let open = x.mouth_open;
    if eyes_shut(e) {
        out.push("eyes closed");
    }
    if smile >= SMILE && open >= LAUGH_OPEN {
        out.push("laughing");
    } else if smile >= SMILE {
        out.push("smiling");
    }
    if open >= MOUTH_OPEN && !out.contains(&"laughing") {
        out.push("mouth open");
    }
    if (x.squint[0] + x.squint[1]) / 2.0 >= SQUINT && !out.contains(&"eyes closed") {
        out.push("squinting");
    }
    if x.brows[0].max((x.brows[1] + x.brows[2]) / 2.0) >= BROWS_UP {
        out.push("brows raised");
    }
    if out.is_empty() {
        out.push("neutral");
    }
    out
}

/// The words that are checked against faces and shipped (#788, the Tech Lead's 1849 rule: 16 of 20 right on JW's faces
/// before a word becomes a tag). On Witchy with Jo and Into The Orchard (face_words_probe, 2026-10-24): "smiling" read
/// about 17 of 20 right, and "eyes closed" is the eyes-closed issue's own rule. "laughing" and "mouth open" had too
/// few faces to judge (3 and 11 over the threshold), and "squinting" (mostly turned or lowered faces), "brows raised"
/// (about 3 of 20: head turns read as raised brows) and "looking at camera" (about 1 of 10 near the limit: lowered lids
/// put the iris at the lids' middle) failed. Those stay in this file for later, with their numbers shown in the Analysis
/// rows, but are no tags and no words in the row.
pub const SHIPPED_WORDS: [&str; 2] = ["smiling", "eyes closed"];

/// The shipped words only, for a face's row and the tags.
pub fn shipped_words(e: &Eyes) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for w in expression_words(e) {
        // A laugh is a smile with the mouth open; the word "laughing" itself is not shipped.
        let w = if w == "laughing" { "smiling" } else { w };
        if SHIPPED_WORDS.contains(&w) && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// How many degrees of gaze a shift of the iris by one eye width is worth. An eyeball turns about 12 mm in its socket
/// while the visible eye is about 30 mm wide, so an iris 0.2 eye-widths (6 mm) off centre is asin(6/12) = 30 degrees
/// of gaze: 150 degrees per eye-width.
pub const GAZE_DEG_PER_EYE_WIDTH: f32 = 150.0;
/// Looking at the camera: the gaze within this many degrees of straight across, and within [`CAMERA_VERT_DEG`] up
/// or down (people look at a lens from a little below as easily as level).
pub const CAMERA_HORIZ_DEG: f32 = 15.0;
pub const CAMERA_VERT_DEG: f32 = 20.0;

/// Where a face looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GazeCall {
    /// At the camera.
    Camera,
    /// Away, towards the viewer's `Left`/`Right`, or `Up`/`Down`, whichever is further off.
    Away(&'static str),
}

/// A [`LookData`] as a [`Gaze`].
pub fn gaze_of(l: &LookData) -> Gaze {
    let one = |e: &EyeLm| {
        let (a, b) = (e.corners[0], e.corners[1]);
        let width = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-6);
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        let dir = [(b[0] - a[0]) / width, (b[1] - a[1]) / width];
        let d = [e.iris[0] - mid[0], e.iris[1] - mid[1]];
        ((d[0] * dir[0] + d[1] * dir[1]) / width, (-d[0] * dir[1] + d[1] * dir[0]) / width)
    };
    let (l_eye, r_eye) = (one(&l.eyes[0]), one(&l.eyes[1]));
    let (cl, cr) = (l.cheeks[0], l.cheeks[1]);
    let bl = l.blend;
    Gaze {
        yaw: (cr[1] - cl[1]).atan2(cr[0] - cl[0]).to_degrees(),
        across: [l_eye.0, r_eye.0],
        down: [l_eye.1, r_eye.1],
        // The viewer's left eye is `Left`: looking towards the viewer's right is "in" for it and "out" for the right eye.
        blend: [((bl[0] - bl[2]) + (bl[3] - bl[1])) / 2.0, ((bl[6] - bl[4]) + (bl[7] - bl[5])) / 2.0],
    }
}

/// The gaze direction in degrees: (across, down), the head's turn plus the eyes' turn in the head. Across is positive
/// to the viewer's right, down positive down. A head turned right (+) with the irises turned back to the left (-) adds
/// up to a look at the camera.
pub fn gaze_degrees(e: &Eyes, g: &Gaze) -> (f32, f32) {
    let across = g.across.iter().sum::<f32>() / 2.0;
    let down = g.down.iter().sum::<f32>() / 2.0;
    (g.yaw + GAZE_DEG_PER_EYE_WIDTH * across, e.pitch.unwrap_or(0.0) + GAZE_DEG_PER_EYE_WIDTH * down)
}

/// Where the face looks, or `None` without a trusted reading, with the eyes shut (a gaze is not read through a
/// closed lid), or in a record made before gaze was measured.
pub fn gaze_call(e: &Eyes) -> Option<GazeCall> {
    let g = gaze_of(e.look.as_ref()?);
    if e.mesh_face < MIN_MESH_FACE || eyes_shut(e) {
        return None;
    }
    let (x, y) = gaze_degrees(e, &g);
    if x.abs() <= CAMERA_HORIZ_DEG && y.abs() <= CAMERA_VERT_DEG {
        return Some(GazeCall::Camera);
    }
    // Whichever overshoots its own limit by more.
    let (ox, oy) = (x.abs() / CAMERA_HORIZ_DEG, y.abs() / CAMERA_VERT_DEG);
    Some(GazeCall::Away(match (ox >= oy, x >= 0.0, y >= 0.0) {
        (true, true, _) => "right",
        (true, false, _) => "left",
        (false, _, true) => "down",
        (false, _, false) => "up",
    }))
}

/// Synthetic landmarks for the tests: two level eyes 40 px wide, irises `across` / `down` eye-widths off their centres,
/// and cheeks 140 px apart turned `yaw` degrees. No blendshape looks.
#[cfg(test)]
pub(crate) fn test_look(yaw: f32, across: f32, down: f32) -> LookData {
    let eye = |x0: f32| EyeLm {
        corners: [[x0, 100.0], [x0 + 40.0, 100.0]],
        upper: [x0 + 20.0, 94.0],
        lower: [x0 + 20.0, 106.0],
        iris: [x0 + 20.0 + across * 40.0, 100.0 + down * 40.0],
    };
    LookData { eyes: [eye(70.0), eye(150.0)], cheeks: [[60.0, 0.0], [200.0, 140.0 * yaw.to_radians().tan()]], blend: [0.0; 8] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eyes(x: Option<Expression>, g: Option<LookData>) -> Eyes {
        Eyes { mesh_face: 0.99, blink: [0.05, 0.05], look_down: [0.0; 2], aspect: [0.3; 2], pitch: Some(0.0), expression: x, look: g, eye_sharp: None }
    }
    fn expr(smile: f32, open: f32, squint: f32, brows: f32) -> Expression {
        Expression { smile: [smile; 2], mouth_open: open, squint: [squint; 2], brows: [brows; 3] }
    }
    fn gaze(yaw: f32, across: f32, down: f32) -> LookData {
        test_look(yaw, across, down)
    }

    #[test]
    fn a_known_blendshape_vector_maps_to_its_words() {
        assert_eq!(expression_words(&eyes(Some(expr(0.0, 0.0, 0.0, 0.0)), None)), ["neutral"]);
        assert_eq!(expression_words(&eyes(Some(expr(0.8, 0.0, 0.0, 0.0)), None)), ["smiling"]);
        assert_eq!(expression_words(&eyes(Some(expr(0.8, 0.5, 0.0, 0.0)), None)), ["laughing"]);
        assert_eq!(expression_words(&eyes(Some(expr(0.0, 0.6, 0.0, 0.0)), None)), ["mouth open"]);
        assert_eq!(expression_words(&eyes(Some(expr(0.0, 0.0, 0.7, 0.0)), None)), ["squinting"]);
        assert_eq!(expression_words(&eyes(Some(expr(0.0, 0.0, 0.0, 0.9)), None)), ["brows raised"]);
        // Several at once, strongest-first order of the checks; a record without the numbers has no words.
        assert_eq!(expression_words(&eyes(Some(expr(0.7, 0.1, 0.0, 0.8)), None)), ["smiling", "brows raised"]);
        assert!(expression_words(&eyes(None, None)).is_empty());
    }

    #[test]
    fn shut_eyes_are_a_word_and_not_a_squint() {
        let mut e = eyes(Some(expr(0.0, 0.0, 0.9, 0.0)), None);
        e.blink = [0.9, 0.85];
        assert_eq!(expression_words(&e), ["eyes closed"]);
        // One eye shut is shut, as the issue has it (the more-closed eye).
        e.blink = [0.9, 0.05];
        assert_eq!(expression_words(&e), ["eyes closed"]);
        // A mesh that lost the face says nothing about the lids.
        e.mesh_face = 0.1;
        assert_eq!(expression_words(&e), ["squinting"]);
    }

    #[test]
    fn iris_offsets_map_to_a_gaze() {
        // Straight at the lens: centred irises, head square on.
        assert_eq!(gaze_call(&eyes(None, Some(gaze(0.0, 0.0, 0.0)))), Some(GazeCall::Camera));
        // Irises 0.2 eye-widths to the viewer's right in a face square on: 30 degrees off, to the right.
        assert_eq!(gaze_call(&eyes(None, Some(gaze(0.0, 0.2, 0.0)))), Some(GazeCall::Away("right")));
        assert_eq!(gaze_call(&eyes(None, Some(gaze(0.0, -0.2, 0.0)))), Some(GazeCall::Away("left")));
        // A head turned 30 degrees right with the eyes turned back to the camera is a look at the camera.
        assert_eq!(gaze_call(&eyes(None, Some(gaze(30.0, -0.2, 0.0)))), Some(GazeCall::Camera));
        // The same head turn with the irises centred looks away, to the right.
        assert_eq!(gaze_call(&eyes(None, Some(gaze(30.0, 0.0, 0.0)))), Some(GazeCall::Away("right")));
        // Irises low in the eyes: down.
        assert_eq!(gaze_call(&eyes(None, Some(gaze(0.0, 0.0, 0.2)))), Some(GazeCall::Away("down")));
        assert_eq!(gaze_call(&eyes(None, Some(gaze(0.0, 0.0, -0.2)))), Some(GazeCall::Away("up")));
    }

    #[test]
    fn no_gaze_through_a_closed_lid_an_untrusted_mesh_or_an_old_record() {
        let mut e = eyes(None, Some(gaze(0.0, 0.0, 0.0)));
        e.blink = [0.9, 0.9];
        assert_eq!(gaze_call(&e), None, "eyes shut");
        e.blink = [0.05, 0.05];
        e.mesh_face = 0.2;
        assert_eq!(gaze_call(&e), None, "the mesh lost the face");
        assert_eq!(gaze_call(&eyes(None, None)), None, "measured before gaze existed");
    }

    #[test]
    fn landmarks_work_out_the_yaw_the_iris_offsets_and_the_blendshape_look() {
        let g = gaze_of(&test_look(0.0, 0.0, 0.0));
        assert!(g.yaw.abs() < 1e-4 && g.across.iter().chain(&g.down).all(|v| v.abs() < 1e-6), "{g:?}");
        // The viewer's right cheek 140 px further away over 140 px apart: 45 degrees, positive.
        assert!((gaze_of(&test_look(45.0, 0.0, 0.0)).yaw - 45.0).abs() < 1e-3);
        assert!((gaze_of(&test_look(-45.0, 0.0, 0.0)).yaw + 45.0).abs() < 1e-3);
        // Irises 8 px right and 4 px down in a 40 px eye: 0.2 across, 0.1 down, in both eyes.
        let g = gaze_of(&test_look(0.0, 0.2, 0.1));
        assert!(g.across.iter().all(|v| (v - 0.2).abs() < 1e-5) && g.down.iter().all(|v| (v - 0.1).abs() < 1e-5), "{g:?}");
        // Lowered lids move neither: the same irises with lids dragged down read the same offsets.
        let mut l = test_look(0.0, 0.2, 0.1);
        for e in &mut l.eyes {
            e.upper[1] = 104.0;
            e.lower[1] = 110.0;
        }
        assert_eq!(gaze_of(&l), g);
        // The blendshapes: in for the viewer's left eye and out for the right look to the viewer's right; down minus up.
        let mut l = test_look(0.0, 0.0, 0.0);
        l.blend = [0.6, 0.0, 0.0, 0.6, 0.0, 0.0, 0.4, 0.4];
        let b = gaze_of(&l).blend;
        assert!((b[0] - 0.6).abs() < 1e-6 && (b[1] - 0.4).abs() < 1e-6, "{b:?}");
    }
}

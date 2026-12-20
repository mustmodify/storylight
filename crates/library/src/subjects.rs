//! People and faces in a frame: what the detectors found, and what is measured
//! inside their boxes. Measurement only; the judgement is in
//! `crate::rubric::{face, subject}`.
//!
//! Runs inside the analysis decode (`analysis::measure`, CONTRIBUTING 6a), on
//! the preview that decode already has:
//!
//! 1. One shared downscale: the preview scaled to [`DETECT_LONG_SIDE`] px on its
//!    long side and turned upright by its EXIF orientation. Both detectors read
//!    it (each makes its own 640 px model input from it), the tiled face pass
//!    cuts its tiles from it, and the person-box measures are made on it.
//! 2. Faces: YuNet at 640, from [`FACE_THRESHOLD`]. People, when the person
//!    model is installed: RT-DETRv2 r18vd (COCO `person`) at 640, scores from
//!    [`PERSON_THRESHOLD`] ([`SMALL_PERSON_THRESHOLD`] for a small box). When
//!    the whole-frame pass finds no face, YuNet may run again on 640 px tiles
//!    of the downscale ([`TileTrigger`] says when), and a face only that pass
//!    finds is kept from [`TILED_FACE_THRESHOLD`] (the trial's rule; it was
//!    tuned on the frames it was judged on,
//!    docs/design/person-detection-trial.md).
//! 3. Face light is measured on the face box cut from the full-size preview,
//!    scaled to at most [`FACE_CROP_PX`] px and turned upright, so a small face
//!    is measured on its own pixels rather than on the shared downscale. Face
//!    sharpness is the existing measure (`sharpness_of`'s whole-image variance
//!    of the Laplacian) on the face box at the scale of the 1000 x 1000 grid the
//!    frame's sharpness is measured on, so the two numbers are comparable.
//!
//! 4. Eyes, when the eye models are installed: for each face at least
//!    [`EYES_MIN_FACE_PX`] tall (the [`MAX_EYE_FACES`], 20, largest), MediaPipe Face
//!    Mesh V2 on a 256 px crop turned so the eyes are level, then Blendshape V2
//!    on its landmarks ([`Eyes`]; docs/design/eye-state-trial.md).
//!
//! Boxes and landmarks are stored as fractions of the upright frame (0..1),
//! which is how the Analysis view draws them over the photo.
//!
//! Which models run is a [`ModelSet`]: the face model is required (without it
//! nothing is detected, the record's `subjects` stays empty, and
//! [`availability`] says why); the person model and the eye models are each
//! optional, and a frame measured without one simply lacks what it gives (no
//! people listed or tagged, no eye reading), never a penalty. The sessions are
//! opened once per process ([`Detectors`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use image::{imageops, RgbImage};
use serde::{Deserialize, Serialize};
use storylight_vision::provider::{OpenOptions, Want as Provider};
use storylight_vision::facemesh::{self, Blendshapes, FaceMesh};
use storylight_vision::rtdetr::{ObjectDet, RtDetr, OBJECT_CLASSES};
use storylight_vision::yunet::YuNet;
use storylight_vision::Detection;

use crate::blown::BlownArea;

/// The detection rules below (thresholds, sizes, the tiled pass). Part of the
/// record's model id, so a change here re-measures rather than mixing old
/// detections with new.
///
/// 8: the scene shares (#789, `crate::scene`) are filled in by the same pass, so one re-measure of every photo gives both; the
/// detection rules themselves did not change.
///
/// 10: an animal is kept from 0.75 like every other object (#517, JW 161): it was 0.5.
pub const RULES_VERSION: u32 = 10;
/// The shared downscale's long side, px.
pub const DETECT_LONG_SIDE: u32 = 1280;
/// RT-DETR `person` confidence kept. Over the 1797 Witchy frames, boxes from
/// 0.30 to 0.45 were nearly all one person in dark clothes against dark woods; the
/// false ones seen were small boxes on a prop in her hand (a spoon 0.32, a
/// stick 0.46), which [`SMALL_PERSON`] handles. See docs/old/decisions-2026-10.md
/// (2026-08-29, people and faces in analysis).
pub const PERSON_THRESHOLD: f32 = 0.4;
/// A person box under this share of the frame is kept only from
/// [`SMALL_PERSON_THRESHOLD`]: the false boxes seen were all small.
pub const SMALL_PERSON: f32 = 0.01;
pub const SMALL_PERSON_THRESHOLD: f32 = 0.6;
/// A person box that is large is kept from this lower score: on the 56 Witchy frames tagged
/// `no-people`, that person was found at 0.10 to 0.39 (dark clothes against dark woods, hat brim, a prop in
/// her lap), 39 of them in a box of a tenth of the frame or more. On Alderbrook Beach (no people in
/// 17 of 18 frames) the rule adds no false person (todo #640).
pub const PERSON_LOW_THRESHOLD: f32 = 0.25;
pub const PERSON_LOW_AREA: f32 = 0.10;

/// Whether a person box of this `score` and share of the frame (0..1) is kept: the usual floors
/// ([`PERSON_THRESHOLD`], [`SMALL_PERSON_THRESHOLD`] for a small box), or the lower floor for a
/// box of [`PERSON_LOW_AREA`] or more.
pub fn keeps_person(score: f32, area: f32) -> bool {
    (score >= PERSON_THRESHOLD && (score >= SMALL_PERSON_THRESHOLD || area >= SMALL_PERSON))
        || (score >= PERSON_LOW_THRESHOLD && area >= PERSON_LOW_AREA)
}

/// An animal box this much inside a person box is the person (a costume, a hat, a cape), not an
/// animal: on the Witchy shoot a witch read as bird, dog, cow, bear and horse. Things (a wine
/// glass, a tie) are not dropped: a person holds them. Over 376 Alderbrook and 205 Safari frames
/// it drops 2 boxes, both on a false person.
pub const ANIMAL_IN_PERSON: f32 = 0.5;

/// The share of `inner` that lies inside `outer`.
fn share_inside(inner: &Rect, outer: &Rect) -> f32 {
    let (w, h) = ((inner.x2.min(outer.x2) - inner.x1.max(outer.x1)).max(0.0), (inner.y2.min(outer.y2) - inner.y1.max(outer.y1)).max(0.0));
    if inner.area() <= 0.0 { 0.0 } else { w * h / inner.area() }
}

/// `objects` without the animals that are mostly inside a person box.
pub fn drop_costume_animals(objects: Vec<Object>, persons: &[Person]) -> Vec<Object> {
    objects
        .into_iter()
        .filter(|o| !(o.animal && persons.iter().any(|p| share_inside(&o.rect, &p.rect) >= ANIMAL_IN_PERSON)))
        .collect()
}

/// RT-DETR confidence kept for an animal in [`OBJECT_CLASSES`]. Over a sample
/// of Safari birds and giraffes (2026-09-05, `examples/objects_probe.rs`) the
/// true ones scored 0.52 to 0.98; JW raised the bar from 0.5 to 0.75 on 2026-11-08 (#517) once the
/// scores showed on the tags: the same as [`THING_THRESHOLD`].
pub const ANIMAL_THRESHOLD: f32 = 0.75;
/// RT-DETR confidence kept for every other [`OBJECT_CLASSES`] class. In the
/// same sample the false ones were 0.56 to 0.73 (a skateboard 0.62 and a car
/// 0.56 in a school hall; kites 0.63 to 0.73, a frisbee 0.66 and a surfboard
/// 0.68 on spread-wing butterflies) and the true `tie` and `book` frames were
/// 0.83 and above. A first guess to be tuned per class on more frames (JW,
/// 2026-09-05: "see whether `tie` is accurate").
pub const THING_THRESHOLD: f32 = 0.75;

/// The confidence kept for the object class at this RT-DETR label index.
pub fn object_threshold(class_index: usize) -> f32 {
    if OBJECT_CLASSES.iter().any(|c| c.0 == class_index && c.2) {
        ANIMAL_THRESHOLD
    } else {
        THING_THRESHOLD
    }
}

/// YuNet confidence kept on the whole-frame run (the trial's 0.6; OpenCV's
/// own default is 0.9, which drops faces in the hat brim's shadow).
pub const FACE_THRESHOLD: f32 = 0.6;
/// A face found only by the tiled pass is kept from this score (trial: the two
/// real ones were 0.81 and 0.83, every false one at 1280 was 0.78 or less).
pub const TILED_FACE_THRESHOLD: f32 = 0.8;
/// The tiled pass's long side (640 px tiles of the shared downscale).
pub const TILE_LONG_SIDE: u32 = 1280;
/// The face crop's long side for the light measures, px.
pub const FACE_CROP_PX: u32 = 256;
/// The light measures use the central part of the face box, this share of its
/// width and height, so hair and background at the box's edges stay out.
pub const FACE_INNER: f32 = 0.7;
/// The light spread is measured on this many blocks across and down the
/// face's central part.
pub const SPREAD_BLOCKS: u32 = 8;

/// The eye models run on faces at least this tall in the full-size preview,
/// px: under it the eyes are a few pixels across.
pub const EYES_MIN_FACE_PX: u32 = 64;
/// The eye models run on at most this many faces per frame, the largest.
pub const MAX_EYE_FACES: usize = 20;
/// For the `eye_cap` example: when not 0, the eye models read this many faces instead of [`MAX_EYE_FACES`]. Not used by
/// the app.
#[doc(hidden)]
pub static EYE_FACES_PROBE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn eye_faces_cap() -> usize {
    match EYE_FACES_PROBE.load(std::sync::atomic::Ordering::Relaxed) {
        0 => MAX_EYE_FACES,
        n => n,
    }
}

pub const RTDETR_FILE: &str = "rtdetr_v2_r18vd.onnx";
pub const YUNET_FILE: &str = "face_detection_yunet_2023mar.onnx";
pub const FACEMESH_FILE: &str = "facemesh_v2.onnx";
pub const BLENDSHAPES_FILE: &str = "blendshapes_v2.onnx";

/// A box as fractions of the upright frame: (x1, y1) top-left, (x2, y2)
/// bottom-right, each 0..1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl Rect {
    pub fn width(&self) -> f32 {
        (self.x2 - self.x1).max(0.0)
    }
    pub fn height(&self) -> f32 {
        (self.y2 - self.y1).max(0.0)
    }
    /// Share of the frame, 0..1.
    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }
    fn shrunk(&self, keep: f32) -> Rect {
        let (dx, dy) = (self.width() * (1.0 - keep) / 2.0, self.height() * (1.0 - keep) / 2.0);
        Rect { x1: self.x1 + dx, y1: self.y1 + dy, x2: self.x2 - dx, y2: self.y2 - dy }
    }
}

/// One person RT-DETR found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub rect: Rect,
    /// RT-DETR's confidence, 0..1.
    pub score: f32,
    /// Blown and near-white area inside the box, as fractions of the box (the
    /// same lines as the whole-frame measure, `crate::blown`), on the shared
    /// downscale. `None` for a box too small to measure.
    pub blown: Option<BlownArea>,
}

/// One non-person object RT-DETR found, of a class in [`OBJECT_CLASSES`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Object {
    /// The tag of its class: `zebra`, `wine-glass`.
    pub class: String,
    /// An animal: tagged `animal` as well.
    pub animal: bool,
    pub rect: Rect,
    /// RT-DETR's confidence, 0..1.
    pub score: f32,
}

/// One face YuNet found, and the light and sharpness measured inside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Face {
    pub rect: Rect,
    /// YuNet's confidence, 0..1.
    pub score: f32,
    /// The subject's right eye, left eye, nose tip, right and left mouth
    /// corner, as fractions of the upright frame.
    pub landmarks: Option<[(f32, f32); 5]>,
    /// Found only by the tiled pass.
    pub tiled: bool,
    /// The face box's size in the full-size preview, px (upright).
    pub px: (u32, u32),
    /// Mean brightness of the face's central part, 0..255 (Rec. 709 luma of the
    /// preview's 8-bit values, like the frame's mean brightness).
    pub luma: Option<f32>,
    /// The face's central part against everything outside the face box, in
    /// stops (log2 of the ratio of their mean linear brightness): below 0 is a
    /// face darker than the rest of the frame.
    pub vs_rest_ev: Option<f32>,
    /// Spread of light across the face's central part, in stops: log2 of the
    /// 90th over the 10th percentile of linear brightness among an 8 x 8 grid
    /// of block means (so features like the eyes average out).
    pub spread_ev: Option<f32>,
    /// The viewer's left half against the right half (split at the nose, or the
    /// box's middle without landmarks), in stops; above 0 is a brighter left.
    pub left_right_ev: Option<f32>,
    /// The top half against the bottom half (split at the nose), in stops;
    /// below 0 is a darker top (a hat brim's shadow).
    pub top_bottom_ev: Option<f32>,
    /// The share of the face box's pixels (full-size preview) with ANY channel at or above [`CLIP_LEVEL`] (#833): skin usually clips in
    /// red first, so a face can be burnt out while few pixels clip in ALL channels (the frame's own blown measure). 0..1.
    #[serde(default)]
    pub clip_any: Option<f32>,
    /// Variance of the Laplacian inside the face box, at the 1000 x 1000
    /// grid's scale (the frame's own sharpness measure).
    pub sharp: Option<f64>,
    /// What the eye models read, when they are installed and the face is big
    /// enough ([`EYES_MIN_FACE_PX`]).
    #[serde(default)]
    pub eyes: Option<Eyes>,
}

/// What the eye models read on one face. Measurement only: whether that makes
/// the eyes open or closed is `crate::rubric::face`'s call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Eyes {
    /// Face Mesh's confidence that its crop holds a face, 0..1. Low on faces
    /// it can't follow (turned far away, tilted hard, half hidden), whose
    /// landmarks are then guesses.
    pub mesh_face: f32,
    /// Blendshapes `eyeBlinkLeft`, `eyeBlinkRight` (MediaPipe's names), 0
    /// (open) to 1 (closed).
    pub blink: [f32; 2],
    /// Blendshapes `eyeLookDownLeft`, `eyeLookDownRight`, 0..1.
    pub look_down: [f32; 2],
    /// Each eye's opening over its width from the mesh's lid points, the
    /// viewer's left eye first.
    pub aspect: [f32; 2],
    /// Head pitch against the camera from the mesh, degrees, positive with the
    /// head tipped down (`facemesh::Mesh::pitch_deg`). Absent in a record made
    /// before it was measured.
    #[serde(default)]
    pub pitch: Option<f32>,
    /// The expression numbers (#788 F1). Absent in a record made under rules before 5.
    #[serde(default)]
    pub expression: Option<crate::expression::Expression>,
    /// The landmarks and blendshapes where the eyes look is worked out from (#788 F2, `crate::expression::gaze_of`).
    /// Absent in a record made under rules before 7.
    #[serde(default)]
    pub look: Option<crate::expression::LookData>,
    /// How sharp each eye is (#788 F3): the variance of the Laplacian of a patch around the eye, cut from the full-size
    /// preview and brought to [`EYE_PATCH_PX`] across the eye so a big face and a small one read alike; the viewer's
    /// left eye first. `None` for an eye under [`EYE_MIN_PX`] across in the preview, and in a record made under rules
    /// before 6. A number to compare frames of one stack by, not a grade: noise inflates it (board 1430).
    #[serde(default)]
    pub eye_sharp: Option<[f64; 2]>,
}

/// Nanoseconds spent in [`eye_sharpness`] since the process began, for the timing probe (#788 F3).
#[doc(hidden)]
pub static EYE_SHARP_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// An eye patch is brought to this many px across the eye before its sharpness is read.
pub const EYE_PATCH_PX: u32 = 48;
/// An eye narrower than this in the full-size preview, px, is too small to read a sharpness from.
pub const EYE_MIN_PX: f32 = 20.0;

/// Where Face Mesh's crop sits in the stored preview, as `eye_crop` cut it: its centre, its side and its turn.
#[derive(Clone, Copy, Debug)]
pub struct CropGeom {
    pub cx: f32,
    pub cy: f32,
    pub size: f32,
    pub angle: f32,
}

impl CropGeom {
    /// The preview pixel a crop pixel came from.
    pub fn to_image(&self, u: f32, v: f32) -> (f32, f32) {
        let step = self.size / facemesh::SIDE as f32;
        let (du, dv) = ((u - facemesh::SIDE as f32 / 2.0) * step, (v - facemesh::SIDE as f32 / 2.0) * step);
        let (c, s) = (self.angle.cos(), self.angle.sin());
        (self.cx + c * du - s * dv, self.cy + s * du + c * dv)
    }
}

/// Each eye's sharpness (see [`Eyes::eye_sharp`]) from `rgb`, the full-size stored preview the crop was cut from.
pub fn eye_sharpness(rgb: &RgbImage, g: &CropGeom, mesh: &facemesh::Mesh) -> Option<[f64; 2]> {
    let started = Instant::now();
    let out = eye_sharpness_inner(rgb, g, mesh);
    EYE_SHARP_NS.fetch_add(started.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
    out
}

fn eye_sharpness_inner(rgb: &RgbImage, g: &CropGeom, mesh: &facemesh::Mesh) -> Option<[f64; 2]> {
    let one = |e: &facemesh::EyePoints| -> Option<f64> {
        let ((u, v), w_crop) = mesh.eye_centre_width(e);
        let (x, y) = g.to_image(u, v);
        let width = w_crop * g.size / facemesh::SIDE as f32;
        if width < EYE_MIN_PX {
            return None;
        }
        // A patch 1.8 eye-widths across: the eye with its lids, lashes and brow-side skin.
        let side = (width * 1.8).round() as i64;
        let (x0, y0) = ((x.round() as i64 - side / 2).max(0), (y.round() as i64 - side / 2).max(0));
        let (x1, y1) = ((x0 + side).min(rgb.width() as i64), (y0 + side).min(rgb.height() as i64));
        if x1 - x0 < side / 2 || y1 - y0 < side / 2 {
            return None;
        }
        let patch = imageops::crop_imm(rgb, x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32).to_image();
        let to = ((EYE_PATCH_PX as f32 * 1.8).round() as u32).max(6);
        let scale = to as f32 / side as f32;
        let (pw, ph) = (((patch.width() as f32 * scale).round() as u32).max(6), ((patch.height() as f32 * scale).round() as u32).max(6));
        let gray = imageops::grayscale(&imageops::resize(&patch, pw, ph, imageops::FilterType::Triangle));
        crate::sharpness_of(&gray).map(|s| s.overall)
    };
    Some([one(&facemesh::EYE_VIEWER_LEFT)?, one(&facemesh::EYE_VIEWER_RIGHT)?])
}

/// What the detectors found in one frame. Stored in the analysis record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subjects {
    /// Which models and rules produced this ([`Detectors::id`]). A record from
    /// other models is measured again when the current ones are available.
    pub models: String,
    /// The execution provider the detectors ran on ("cpu", "directml").
    pub provider: String,
    /// The upright full-size preview's size, px.
    pub preview_px: (u32, u32),
    /// Most confident first. Empty when nobody was found, and when the person
    /// model isn't installed ([`Subjects::persons_searched`]).
    pub persons: Vec<Person>,
    /// Largest first.
    pub faces: Vec<Face>,
    /// The tiled face pass ran ([`TileTrigger`]).
    pub tiled: bool,
    /// The person model ran. Without it, no person found means "not looked
    /// for", not "nobody there". Records from before it was optional were all
    /// made with it.
    #[serde(default = "yes")]
    pub persons_searched: bool,
    /// The [`OBJECT_CLASSES`] objects, most confident first. Records made
    /// under rules before 3 lack the field and are measured again.
    #[serde(default)]
    pub objects: Vec<Object>,
    /// How many of the largest faces the eye models were allowed to read when this was measured. Records from
    /// before the cap was raised to 20 (#713) say 6, and are measured again when a frame had more faces to read
    /// ([`Subjects::eyes_capped`]).
    #[serde(default = "old_eye_cap")]
    pub eye_cap: usize,
}

fn old_eye_cap() -> usize {
    6
}

impl Subjects {
    /// Whether the eye models left faces unread that the current cap would read: measured under a smaller cap, and
    /// more faces qualified (tall enough, with landmarks) than that cap let through.
    pub fn eyes_capped(&self) -> bool {
        let eligible = self.faces.iter().filter(|f| f.px.1 >= EYES_MIN_FACE_PX && f.landmarks.is_some()).count();
        self.models.contains("facemesh_v2") && self.eye_cap < eye_faces_cap() && eligible > self.eye_cap
    }
}

fn yes() -> bool {
    true
}

// ------------------------------------------------------------------ the models

/// Where the model files are: the first folder of [`model_dirs`] that holds the face model ([`YUNET_FILE`], which
/// every face feature needs) and whose copy has the sha256 it must have. A development build in `<repo>\target\debug`
/// finds `<repo>\models`, which `crates/vision/fetch-models.ps1` fills.
pub fn models_dir() -> Result<PathBuf, String> {
    models_dir_for(YUNET_FILE)
}

/// The folder the app downloads models into: next to the catalog, where the user's own data lives and the
/// program's install folder (which may not be writable) does not matter (`%APPDATA%\Storylight\models`).
pub fn user_models_dir() -> PathBuf {
    storylight_ingest::localdata::roaming_dir().join("Storylight").join("models")
}

/// Every folder the model lookups search, in order (#371): `STORYLIGHT_MODELS` alone if it is set; else the `models`
/// folder next to the program, [`user_models_dir`], and, when the program runs from a cargo `target` folder, the
/// `models` folder beside that `target` (the repo root, which a development build and its test binaries need).
/// Nothing else: a folder further up, which another account on the machine may have made, is never searched.
/// Folders that do not exist are included (the caller asks what each holds).
pub fn model_dirs() -> Vec<PathBuf> {
    search_list(std::env::var("STORYLIGHT_MODELS").ok().as_deref(), std::env::current_exe().ok().as_deref(), user_models_dir())
}

fn search_list(env: Option<&str>, exe: Option<&Path>, user: PathBuf) -> Vec<PathBuf> {
    if let Some(v) = env {
        return vec![PathBuf::from(v)];
    }
    let mut dirs = Vec::new();
    if let Some(d) = exe.and_then(Path::parent) {
        dirs.push(d.join("models"));
    }
    dirs.push(user);
    let target = exe.and_then(|e| e.ancestors().skip(1).find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("target"))));
    if let Some(root) = target.and_then(Path::parent) {
        let repo = root.join("models");
        if !dirs.contains(&repo) {
            dirs.push(repo);
        }
        // A test binary (`target\<profile>\deps`) of a git WORKTREE has no models of its own: they are downloaded once, into the main checkout.
        // Searched last, read-only, and each model in it still has to have its sha256 like any other copy (FPA 4175 a).
        if exe.and_then(Path::parent).and_then(Path::file_name).is_some_and(|n| n.eq_ignore_ascii_case("deps")) {
            if let Some(main) = main_checkout_of(root) {
                let shared = main.join("models");
                if !dirs.contains(&shared) {
                    dirs.push(shared);
                }
            }
        }
    }
    dirs
}

/// The main checkout a git worktree at `root` belongs to: `root\.git` of a worktree is a file reading `gitdir: <main>\.git\worktrees\<name>`.
/// None for the main checkout itself (its `.git` is a folder) and for a folder that is not a checkout. Reads one small file; touches nothing.
fn main_checkout_of(root: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(root.join(".git")).ok()?;
    let gitdir = PathBuf::from(text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim());
    let dot_git = gitdir.ancestors().find(|a| a.file_name().is_some_and(|n| n == ".git"))?;
    dot_git.parent().map(Path::to_path_buf)
}

/// `STORYLIGHT_REQUIRE_MODELS` is set (the gate command sets it beside `STORYLIGHT_REQUIRE_GPU`, CONTRIBUTING section 3): a model that cannot be found
/// FAILS the run instead of the test quietly taking the no-model branch and reporting "ok" for something that never ran.
pub fn models_required() -> bool {
    required_in(std::env::var("STORYLIGHT_REQUIRE_MODELS").ok().as_deref())
}

fn required_in(value: Option<&str>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0")
}

/// A lookup in the folders [`model_dirs`] gives found no `what`. A skip, unless models are required: then it is a failure. A test that means to see the
/// model absent says so with `STORYLIGHT_MODELS` (a folder of its own) or by passing the folders itself, and is never failed here.
pub fn missing_model(what: &str) {
    refuse_skip(models_required(), std::env::var("STORYLIGHT_MODELS").is_ok(), what, &model_dirs());
}

/// The panic of [`missing_model`], from its inputs: `required` (STORYLIGHT_REQUIRE_MODELS), `own_folder` (the test chose its models folder itself).
fn refuse_skip(required: bool, own_folder: bool, what: &str, dirs: &[PathBuf]) {
    if required && !own_folder {
        panic!("{what} is not installed, and STORYLIGHT_REQUIRE_MODELS is set: the tests that need it cannot be skipped on this machine (looked in {})", folders(dirs));
    }
}

/// The folder that holds model file `file`, for a feature that needs only that one model (the AI masks do
/// not need the face model): the first folder of [`model_dirs`] with a copy that has the sha256 it must have.
pub fn models_dir_for(file: &str) -> Result<PathBuf, String> {
    let dirs = model_dirs();
    find_in(&dirs, file, &check_known).ok_or_else(|| {
        missing_model(file);
        if std::env::var("STORYLIGHT_MODELS").is_ok() {
            format!("STORYLIGHT_MODELS is {} but it doesn't hold {file}{}", dirs[0].display(), differs_note(&dirs, file))
        } else if file == YUNET_FILE {
            format!(
                "the face model ({YUNET_FILE}) was not found in {}{}; crates/vision/fetch-models.ps1 downloads it",
                folders(&dirs),
                differs_note(&dirs, file)
            )
        } else {
            format!(
                "the model {file} is not installed in {}{} (models_list says which are; models_download_run fetches one that can be; or put the file in {})",
                folders(&dirs),
                differs_note(&dirs, file),
                user_models_dir().display()
            )
        }
    })
}

fn folders(dirs: &[PathBuf]) -> String {
    dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", ")
}

/// " (the copy in <folder> was skipped: hash differs)" for the folders that hold `file` with the wrong content.
fn differs_note(dirs: &[PathBuf], file: &str) -> String {
    let bad: Vec<String> = dirs.iter().filter(|d| d.join(file).is_file() && check_known(d, file).is_err()).map(|d| d.display().to_string()).collect();
    if bad.is_empty() {
        String::new()
    } else {
        format!(" (the copy in {} was skipped: hash differs)", bad.join(", "))
    }
}

/// The first of `dirs` holding `file` that `usable` accepts; a copy it refuses is skipped.
fn find_in(dirs: &[PathBuf], file: &str, usable: &dyn Fn(&Path, &str) -> Result<(), String>) -> Option<PathBuf> {
    dirs.iter().find(|d| d.join(file).is_file() && usable(d, file).is_ok()).cloned()
}

/// Does the copy of `file` in `dir` have the sha256 it must have? A file the app has no known hash for passes
/// (it is not a model the app loads). Each copy is hashed once per process (until its size or time changes) and a
/// refusal is logged once, naming the file, its folder and "hash differs".
fn check_known(dir: &Path, file: &str) -> Result<(), String> {
    let Some(want) = storylight_vision::models::known_sha256(file) else { return Ok(()) };
    static SEEN: Mutex<Option<HashMap<PathBuf, (u64, Option<std::time::SystemTime>, bool)>>> = Mutex::new(None);
    let path = dir.join(file);
    let stamp = std::fs::metadata(&path).map(|m| (m.len(), m.modified().ok())).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let mut g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    let ok = match map.get(&path) {
        Some((len, time, ok)) if (*len, *time) == stamp => *ok,
        _ => {
            let ok = sha256_hex(&path).is_ok_and(|h| h == want);
            if !ok {
                eprintln!("model {file} in {}: hash differs from the known one; the copy is skipped", dir.display());
            }
            map.insert(path, (stamp.0, stamp.1, ok));
            ok
        }
    };
    if ok {
        Ok(())
    } else {
        Err(format!("{file} in {}: hash differs", dir.display()))
    }
}

/// The models one folder holds, and so what a detection run does. The face
/// model is required; the others are optional, each adding what it measures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelSet {
    pub dir: PathBuf,
    /// The person model is there and not switched off: people are looked for.
    pub person: bool,
    /// Face Mesh and the blendshape model are both there: eyes are read.
    pub eyes: bool,
}

impl ModelSet {
    /// What `dir` holds. `STORYLIGHT_PERSON_DETECTOR=off` leaves the person
    /// model out even when its file is there (to run, or measure, the
    /// configuration without it).
    pub fn in_dir(dir: &Path) -> ModelSet {
        Self::in_dir_with(dir, &check_known)
    }

    /// [`ModelSet::in_dir`], with `usable` deciding whether a file that is there counts (#371: a copy whose
    /// sha256 differs from the known one is left out, and so is not loaded).
    fn in_dir_with(dir: &Path, usable: &dyn Fn(&Path, &str) -> Result<(), String>) -> ModelSet {
        let off = std::env::var("STORYLIGHT_PERSON_DETECTOR").is_ok_and(|v| v.eq_ignore_ascii_case("off"));
        let has = |f: &str| dir.join(f).is_file() && usable(dir, f).is_ok();
        ModelSet { dir: dir.to_path_buf(), person: !off && has(RTDETR_FILE), eyes: has(FACEMESH_FILE) && has(BLENDSHAPES_FILE) }
    }

    /// When the tiled face pass runs with this set.
    pub fn tile_trigger(&self) -> TileTrigger {
        if self.person {
            TileTrigger::PersonWithoutFace
        } else {
            TileTrigger::NoFace
        }
    }
}

/// When the tiled face pass (YuNet on 640 px tiles of the 1280 px downscale)
/// runs after the whole-frame pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileTrigger {
    /// A person was found and no face: the rule with the person model, from
    /// the person-detection trial.
    PersonWithoutFace,
    /// No face was found: the rule without the person model.
    NoFace,
}

impl TileTrigger {
    pub fn wants_tiles(self, persons_found: usize, faces_found: usize) -> bool {
        faces_found == 0
            && match self {
                TileTrigger::PersonWithoutFace => persons_found > 0,
                TileTrigger::NoFace => true,
            }
    }
}

/// The provider to run on: the CPU unless `STORYLIGHT_VISION_PROVIDER` is
/// `gpu` (DirectML, falling back to the CPU). The trial measured DirectML no
/// faster in a real pass (docs/design/person-detection-trial.md).
fn provider() -> Provider {
    // the one reader of the setting is in crates/vision (#191); the subjects' own default stays the CPU, as measured
    Provider::from_env_or(Provider::Cpu)
}

/// How many sessions of each model may exist, and the ONNX Runtime threads
/// each uses (see [`Detectors`]). `STORYLIGHT_VISION_SESSIONS` and
/// `STORYLIGHT_VISION_THREADS` override them, for measuring.
fn pool_shape() -> (usize, usize) {
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok()).filter(|n| *n > 0);
    (env("STORYLIGHT_VISION_SESSIONS").unwrap_or(SESSIONS), env("STORYLIGHT_VISION_THREADS").unwrap_or(THREADS))
}

/// See [`Detectors`].
const SESSIONS: usize = 1;
const THREADS: usize = 4;

/// What lending a session pair to a run came to ([`Detectors::with`]).
pub(crate) enum Lent<T> {
    Done(T),
    /// No pair could be opened (a reopen after a panic failed, memory is short, the provider is lost): about the
    /// pool, not about the frame, so another pass may work.
    NoPair,
    /// The run panicked on this input.
    Panicked,
}

impl<T> Lent<T> {
    fn done(self) -> Option<T> {
        match self {
            Lent::Done(v) => Some(v),
            _ => None,
        }
    }
}

/// How one frame's detection came out (#370).
pub(crate) enum Outcome {
    Measured(Subjects),
    /// The detectors could not be used right now (none available, or no session could be opened): nothing is said
    /// about this frame, and a later pass tries again.
    Unavailable,
    /// The models ran on this frame and failed (an error or a panic): the same models will fail on it again.
    Failed,
}

/// The outcome of a model run that was lent a pair: a pool that could not lend one is not the frame's failure.
fn run_outcome<T>(lent: Lent<anyhow::Result<T>>) -> Result<T, Outcome> {
    match lent {
        Lent::Done(Ok(v)) => Ok(v),
        Lent::Done(Err(_)) | Lent::Panicked => Err(Outcome::Failed),
        Lent::NoPair => Err(Outcome::Unavailable),
    }
}

/// One session of each installed model.
struct Pair {
    face: YuNet,
    person: Option<RtDetr>,
    eyes: Option<(FaceMesh, Blendshapes)>,
}

/// The open detectors, shared by every chore thread. A run needs its session
/// exclusively (`ort`'s `Session::run` takes `&mut`), so sessions are lent out
/// from a small pool: up to `max` pairs, each opened the first time every
/// existing one is busy, never per frame. See docs/old/decisions-2026-10.md
/// (2026-08-29, subjects) for the shapes measured.
pub(crate) struct Detectors {
    /// Model names + sha256 prefixes + [`RULES_VERSION`].
    pub id: String,
    pub provider: String,
    pub set: ModelSet,
    want: Provider,
    threads: usize,
    pool: Pool<Pair>,
}

/// A small pool of things lent out one at a time: up to `max`, each opened the first time every existing one is busy.
/// Generic so the waiting can be tested without models.
struct Pool<P> {
    max: usize,
    /// The free ones, and how many exist (free or lent).
    free: Mutex<(Vec<P>, usize)>,
    returned: Condvar,
    /// How many urgent callers (an action: someone is waiting, #535) wait for one right now. Read and changed only with `free`
    /// locked. While it is above 0 a background caller takes none, free or new, so the one that comes back goes to the action:
    /// the action waits for the chore's current item, never for the next one.
    urgent_waiting: std::sync::atomic::AtomicUsize,
}

impl<P> Pool<P> {
    fn new(max: usize, first: P) -> Pool<P> {
        Pool { max: max.max(1), free: Mutex::new((vec![first], 1)), returned: Condvar::new(), urgent_waiting: std::sync::atomic::AtomicUsize::new(0) }
    }

    /// Run `f` with one, waiting for one if all `max` are busy; `open` makes a new one. `NoPair` when none can be had (nothing exists
    /// and opening failed), or when `f` panics: that one is dropped rather than lent out again, and its slot freed, so a later caller
    /// opens a fresh one instead of waiting for it forever. `urgent` callers go ahead of the others that wait (see `urgent_waiting`).
    fn lend<T>(&self, urgent: bool, open: impl Fn() -> Result<P, String>, f: impl FnOnce(&mut P) -> T) -> Lent<T> {
        use std::sync::atomic::Ordering::Relaxed;
        // An open that failed once is not tried again by this caller: it takes a free one, waits for a lent one, or gives up.
        let mut open_failed = false;
        let mut counted = false;
        let mut item = {
            let mut g = self.free.lock().unwrap_or_else(|e| e.into_inner());
            if urgent {
                self.urgent_waiting.fetch_add(1, Relaxed);
                counted = true;
            }
            loop {
                // A background caller lets an urgent one go first, however many are free.
                let yields = !urgent && self.urgent_waiting.load(Relaxed) > 0 && g.1 > 0;
                if !yields {
                    if let Some(p) = g.0.pop() {
                        break p;
                    }
                }
                if !yields && g.1 < self.max && !open_failed {
                    g.1 += 1;
                    drop(g);
                    match open() {
                        Ok(p) => break p,
                        Err(_) => {
                            open_failed = true;
                            g = self.free.lock().unwrap_or_else(|e| e.into_inner());
                            g.1 -= 1;
                            // The ones waiting must look again: with none left to come back, they would wait for ever.
                            self.returned.notify_all();
                            // Back to the top, not to waiting: one may have come back while this was opening.
                            continue;
                        }
                    }
                }
                if g.1 == 0 {
                    if counted {
                        self.urgent_waiting.fetch_sub(1, Relaxed);
                        self.returned.notify_all();
                    }
                    return Lent::NoPair;
                }
                g = self.returned.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        };
        if counted {
            // Served: the background callers that stood aside may look again.
            let _g = self.free.lock().unwrap_or_else(|e| e.into_inner());
            self.urgent_waiting.fetch_sub(1, Relaxed);
            drop(_g);
            self.returned.notify_all();
        }
        let out =std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut item)));
        {
            let mut g = self.free.lock().unwrap_or_else(|e| e.into_inner());
            if out.is_ok() {
                g.0.push(item);
            } else {
                g.1 -= 1;
            }
        }
        self.returned.notify_all();
        match out {
            Ok(v) => Lent::Done(v),
            Err(_) => Lent::Panicked,
        }
    }

    fn opened(&self) -> usize {
        self.free.lock().unwrap_or_else(|e| e.into_inner()).1
    }
}

fn sha256_prefix(p: &Path) -> Result<String, String> {
    Ok(sha256_hex(p)?[..12].to_string())
}

fn sha256_hex(p: &Path) -> Result<String, String> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(p).map_err(|e| format!("can't read {}: {e}", p.display()))?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("can't read {}: {e}", p.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

impl Detectors {
    fn open(dir: &Path) -> Result<Detectors, String> {
        let (max, threads) = pool_shape();
        let want = provider();
        let set = ModelSet::in_dir(dir);
        let id = models_id(&set)?;
        let first = Self::open_pair(&set, want, threads)?;
        let provider = first.face.opened.active.label().to_string();
        Ok(Detectors {
            id,
            provider,
            set,
            want,
            threads,
            pool: Pool::new(max, first),
        })
    }

    fn open_pair(set: &ModelSet, want: Provider, threads: usize) -> Result<Pair, String> {
        // ONNX Runtime's own threads start at the lowest priority, like the
        // chore threads that call it, so a detection never competes with an
        // action (CONTRIBUTING principles 2 and 4). Every session, the eye
        // models' included, is opened with these options.
        let opts = OpenOptions {
            intra_threads: threads,
            no_spin: true,
            on_thread_start: Some(crate::lowest_current_thread_priority),
            ..Default::default()
        };
        let dir = &set.dir;
        let e = |e: anyhow::Error| format!("{e}");
        let face = YuNet::open(&dir.join(YUNET_FILE), want, opts, 640).map_err(e)?;
        let person = if set.person { Some(RtDetr::open(&dir.join(RTDETR_FILE), want, opts, 640).map_err(e)?) } else { None };
        // The eye models are small: one thread each runs them on the calling
        // chore thread.
        let one = OpenOptions { intra_threads: 1, ..opts };
        let eyes = if set.eyes {
            Some((FaceMesh::open(&dir.join(FACEMESH_FILE), want, one).map_err(e)?, Blendshapes::open(&dir.join(BLENDSHAPES_FILE), want, one).map_err(e)?))
        } else {
            None
        };
        Ok(Pair { face, person, eyes })
    }

    /// Run `f` with a pair of sessions, waiting for one if all are busy ([`Pool::lend`]).
    fn with<T>(&self, f: impl FnOnce(&mut Pair) -> T) -> Lent<T> {
        // A thread in background mode is a chore; any other is an action, and goes ahead of the chores that wait (#535).
        self.pool.lend(!crate::in_background_mode(), || Self::open_pair(&self.set, self.want, self.threads), f)
    }

    /// How many session pairs are open (for the probe).
    fn opened(&self) -> usize {
        self.pool.opened()
    }
}

/// The id a detection with `set` carries: each model's name and sha256 prefix,
/// and [`RULES_VERSION`]. A record with another id is measured again.
fn models_id(set: &ModelSet) -> Result<String, String> {
    let mut id = format!("yunet_2023mar@{}", sha256_prefix(&set.dir.join(YUNET_FILE))?);
    if set.person {
        id = format!("rtdetr_v2_r18vd@{}+{id}", sha256_prefix(&set.dir.join(RTDETR_FILE))?);
    }
    if set.eyes {
        id += &format!("+facemesh_v2@{}+blendshapes_v2@{}", sha256_prefix(&set.dir.join(FACEMESH_FILE))?, sha256_prefix(&set.dir.join(BLENDSHAPES_FILE))?);
    }
    Ok(format!("{id}+rules{RULES_VERSION}"))
}

/// Opened detectors by models folder. An open that failed is remembered too,
/// so a broken model file is not reopened for every frame.
static OPEN: Mutex<Option<HashMap<PathBuf, Result<Arc<Detectors>, String>>>> = Mutex::new(None);

pub(crate) fn detectors() -> Result<Arc<Detectors>, String> {
    let dir = models_dir()?;
    let mut g = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(r) = map.get(&dir) {
        return r.clone();
    }
    // Opening the first sessions also checks the files are models ONNX Runtime
    // can load, and hashes them for the id. Once per folder per process.
    let r = std::panic::catch_unwind(|| Detectors::open(&dir))
        .unwrap_or_else(|_| Err("opening the models panicked".into()))
        .map(Arc::new);
    map.insert(dir, r.clone());
    r
}

/// The id a fresh detection would carry, or why there are no detectors.
pub fn availability() -> Result<String, String> {
    detectors().map(|d| d.id.clone())
}

/// Which models the detectors run, or why there are none.
pub fn model_set() -> Result<ModelSet, String> {
    detectors().map(|d| d.set.clone())
}

// ------------------------------------------------------------- the measuring

/// Milliseconds per stage, for the probe.
#[derive(Clone, Copy, Debug, Default)]
pub struct StageMs {
    pub downscale: f64,
    pub orient: f64,
    pub person: f64,
    pub face: f64,
    pub tiles: f64,
    pub measure: f64,
    /// Face crops, Face Mesh and the blendshapes, every face together.
    pub eyes: f64,
    pub wait: f64,
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// Rotate `img` upright for EXIF orientation `o` (all 8, the one helper in the ingest crate that the thumbnails use too).
pub(crate) fn upright(img: RgbImage, o: u32) -> RgbImage {
    storylight_ingest::orient(img, o)
}

/// `img` shrunk by the whole factor `k`: each output pixel the mean of a k x k
/// block (a ragged right or bottom edge is dropped, under k px). One pass over
/// the source, summing rows into a buffer.
pub(crate) fn box_down(img: &RgbImage, k: u32) -> RgbImage {
    let (w, h) = (img.width() / k, img.height() / k);
    let mut out = RgbImage::new(w.max(1), h.max(1));
    if w == 0 || h == 0 {
        return out;
    }
    let src = img.as_raw();
    let stride = img.width() as usize * 3;
    let mut acc = vec![0u32; w as usize * 3];
    let n = k * k;
    for oy in 0..h {
        acc.iter_mut().for_each(|a| *a = 0);
        for dy in 0..k {
            let row = &src[(oy * k + dy) as usize * stride..][..stride];
            for ox in 0..w as usize {
                let px = &row[ox * k as usize * 3..][..k as usize * 3];
                let a = &mut acc[ox * 3..ox * 3 + 3];
                for c in px.chunks_exact(3) {
                    a[0] += c[0] as u32;
                    a[1] += c[1] as u32;
                    a[2] += c[2] as u32;
                }
            }
        }
        let dst = &mut out.as_mut()[oy as usize * w as usize * 3..][..w as usize * 3];
        for (d, a) in dst.iter_mut().zip(&acc) {
            *d = ((*a + n / 2) / n) as u8;
        }
    }
    out
}

/// An upright fraction (u, v) back to the stored (unrotated) image's
/// fractions, for orientation `o`.
fn to_stored(u: f32, v: f32, o: u32) -> (f32, f32) {
    match o {
        3 => (1.0 - u, 1.0 - v),
        6 => (v, 1.0 - u),
        8 => (1.0 - v, u),
        _ => (u, v),
    }
}

fn rect_to_stored(r: &Rect, o: u32) -> Rect {
    let (a, b) = (to_stored(r.x1, r.y1, o), to_stored(r.x2, r.y2, o));
    Rect { x1: a.0.min(b.0), y1: a.1.min(b.1), x2: a.0.max(b.0), y2: a.1.max(b.1) }
}

/// The pixel rectangle (x, y, w, h) of `r` in a `w` x `h` image, at least 1 px.
fn px_rect(r: &Rect, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let x1 = ((r.x1.clamp(0.0, 1.0) * w as f32).floor() as u32).min(w.saturating_sub(1));
    let y1 = ((r.y1.clamp(0.0, 1.0) * h as f32).floor() as u32).min(h.saturating_sub(1));
    let x2 = ((r.x2.clamp(0.0, 1.0) * w as f32).ceil() as u32).clamp(x1 + 1, w);
    let y2 = ((r.y2.clamp(0.0, 1.0) * h as f32).ceil() as u32).clamp(y1 + 1, h);
    (x1, y1, x2 - x1, y2 - y1)
}

fn luma8(p: &image::Rgb<u8>) -> f32 {
    let [r, g, b] = p.0;
    0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32
}

/// An 8-bit sRGB level as linear light, 0..1.
fn linear(v: f32) -> f32 {
    let c = (v / 255.0).clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// log2(a / b), each floored so black doesn't give infinity.
fn stops(a: f32, b: f32) -> f32 {
    const FLOOR: f32 = 1e-4;
    (a.max(FLOOR) / b.max(FLOOR)).log2()
}

/// The person-box and face measures of one frame, from its decoded (stored,
/// unrotated) preview. `None` when there are no detectors or a model run
/// fails.
pub(crate) fn measure_timed(path: &str, rgb: &RgbImage) -> (Option<Subjects>, StageMs) {
    let (outcome, ms) = measure_outcome(path, rgb);
    (if let Outcome::Measured(s) = outcome { Some(s) } else { None }, ms)
}

/// [`measure_timed`], saying why when there is nothing (#370): the analysis pass records a failure only for the frame's own.
pub(crate) fn measure_outcome(path: &str, rgb: &RgbImage) -> (Outcome, StageMs) {
    let _span = storylight_flight::span("subjects.detect", "analysis"); // the flight recorder (#763)
    let mut t_ms = StageMs::default();
    let Ok(det) = detectors() else { return (Outcome::Unavailable, t_ms) };
    let o = storylight_ingest::orientation_of(Path::new(path));

    let t = Instant::now();
    let long = rgb.width().max(rgb.height()).max(1);
    let s = (DETECT_LONG_SIDE as f32 / long as f32).min(1.0);
    let (sw, sh) = (((rgb.width() as f32 * s).round() as u32).max(1), ((rgb.height() as f32 * s).round() as u32).max(1));
    // From a 45 MP preview a Triangle resize took ~315 ms (more than the
    // decode) and `thumbnail` ~117 ms; an integer box average to just above
    // the size, then Triangle the rest of the way, is cheaper (see `box_down`).
    let k = (long / DETECT_LONG_SIDE).max(1);
    let small = if k > 1 { imageops::resize(&box_down(rgb, k), sw, sh, imageops::FilterType::Triangle) } else { imageops::resize(rgb, sw, sh, imageops::FilterType::Triangle) };
    t_ms.downscale = ms(t);
    let t = Instant::now();
    let small = upright(small, o);
    t_ms.orient = ms(t);
    let (uw, uh) = (small.width() as f32, small.height() as f32);

    let t_wait = Instant::now();
    let trigger = det.set.tile_trigger();
    let found = det.with(|pair| -> anyhow::Result<(Vec<Detection>, Vec<ObjectDet>, Vec<Detection>, Vec<Detection>, bool, StageMs)> {
        let mut st = StageMs::default();
        let (persons, objects) = match pair.person.as_mut() {
            Some(model) => {
                let (mut p, objects) = model.detect_all(&small, PERSON_LOW_THRESHOLD, object_threshold)?;
                p.dets.retain(|d| keeps_person(d.score, d.bbox.area() / (uw * uh)));
                st.person = p.timing.total_ms();
                (p.dets, objects)
            }
            None => (Vec::new(), Vec::new()),
        };
        let f = pair.face.detect(&small, FACE_THRESHOLD)?;
        st.face = f.timing.total_ms();
        let tiled = trigger.wants_tiles(persons.len(), f.dets.len());
        let tiles = if tiled {
            let t = pair.face.detect_tiles(&small, FACE_THRESHOLD, TILE_LONG_SIDE)?;
            st.tiles = t.timing.total_ms();
            t.dets.into_iter().filter(|d| d.score >= TILED_FACE_THRESHOLD).collect()
        } else {
            Vec::new()
        };
        Ok((persons, objects, f.dets, tiles, tiled, st))
    });
    let (persons, objects, faces, tiled_faces, tiled, st) = match run_outcome(found) {
        Ok(v) => v,
        Err(o) => return (o, t_ms),
    };
    t_ms.wait = (ms(t_wait) - st.person - st.face - st.tiles).max(0.0);
    t_ms.person = st.person;
    t_ms.face = st.face;
    t_ms.tiles = st.tiles;

    let t = Instant::now();
    let frac = |d: &Detection| Rect { x1: d.bbox.x1 / uw, y1: d.bbox.y1 / uh, x2: d.bbox.x2 / uw, y2: d.bbox.y2 / uh };
    let mut persons: Vec<Person> = persons
        .iter()
        .map(|d| {
            let rect = frac(d);
            let (x, y, w, h) = px_rect(&rect, small.width(), small.height());
            let blown = (w >= 4 && h >= 4).then(|| imageops::crop_imm(&small, x, y, w, h).to_image()).and_then(|c| crate::blown::blown_of(&c));
            Person { rect, score: d.score, blown }
        })
        .collect();
    persons.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.rect.area().total_cmp(&a.rect.area())));
    let objects: Vec<Object> = objects
        .iter()
        .map(|o| {
            let (_, tag, animal) = OBJECT_CLASSES[o.class];
            Object { class: tag.to_string(), animal, rect: frac(&o.detection), score: o.detection.score }
        })
        .collect();
    let objects = drop_costume_animals(objects, &persons);

    // The downscale's linear brightness, once, for every face's "rest of the
    // frame".
    let small_lin = Lin::of(&small);
    let (pw, ph) = if matches!(o, 5..=8) { (rgb.height(), rgb.width()) } else { (rgb.width(), rgb.height()) };
    let mut out_faces: Vec<Face> = faces
        .iter()
        .map(|d| (d, false))
        .chain(tiled_faces.iter().map(|d| (d, true)))
        .map(|(d, tiled)| {
            let rect = frac(d);
            let landmarks = d.landmarks.map(|lm| lm.map(|(x, y)| (x / uw, y / uh)));
            let mut face = Face {
                rect,
                score: d.score,
                landmarks,
                tiled,
                px: ((rect.width() * pw as f32).round() as u32, (rect.height() * ph as f32).round() as u32),
                luma: None,
                vs_rest_ev: None,
                spread_ev: None,
                left_right_ev: None,
                top_bottom_ev: None,
                clip_any: None,
                sharp: None,
                eyes: None,
            };
            measure_face(&mut face, rgb, &small_lin, o);
            face
        })
        .collect();
    out_faces.sort_by(|a, b| b.rect.area().total_cmp(&a.rect.area()));
    t_ms.measure = ms(t);

    if det.set.eyes {
        let t = Instant::now();
        let crops: Vec<(usize, (RgbImage, CropGeom))> = out_faces
            .iter()
            .enumerate()
            .filter(|(_, f)| f.px.1 >= EYES_MIN_FACE_PX && f.landmarks.is_some())
            .take(eye_faces_cap())
            .map(|(i, f)| (i, eye_crop(f, rgb, o)))
            .collect();
        if !crops.is_empty() {
            let read = det.with(|pair| -> Vec<(usize, Eyes)> {
                let Some((mesh, shapes)) = pair.eyes.as_mut() else { return Vec::new() };
                crops.iter().filter_map(|(i, (c, g))| read_eyes(mesh, shapes, c, rgb, g).map(|e| (*i, e))).collect()
            });
            for (i, e) in read.done().unwrap_or_default() {
                out_faces[i].eyes = Some(e);
            }
        }
        t_ms.eyes = ms(t);
    }

    let subjects = Subjects {
        models: det.id.clone(),
        provider: det.provider.clone(),
        preview_px: (pw, ph),
        persons,
        faces: out_faces,
        tiled,
        persons_searched: det.set.person,
        objects,
        eye_cap: eye_faces_cap(),
    };
    (Outcome::Measured(subjects), t_ms)
}

/// The face's Face Mesh input: centred on the box, a square of
/// [`facemesh::CROP_SCALE`] times its longer side, turned so the line from the
/// subject's right eye to their left is level. Cut from the full-size stored
/// preview `rgb` (orientation `o`), so the box and eyes are first mapped into
/// its pixels.
fn eye_crop(f: &Face, rgb: &RgbImage, o: u32) -> (RgbImage, CropGeom) {
    let (w, h) = (rgb.width() as f32, rgb.height() as f32);
    let px = |(u, v): (f32, f32)| {
        let (x, y) = to_stored(u, v, o);
        (x * w, y * h)
    };
    let lm = f.landmarks.expect("filtered for landmarks");
    let (cx, cy) = px(((f.rect.x1 + f.rect.x2) / 2.0, (f.rect.y1 + f.rect.y2) / 2.0));
    let (ax, ay) = px(lm[0]);
    let (bx, by) = px(lm[1]);
    let size = f.px.0.max(f.px.1) as f32 * facemesh::CROP_SCALE;
    let angle = (by - ay).atan2(bx - ax);
    (facemesh::face_crop(rgb, cx, cy, size, angle), CropGeom { cx, cy, size, angle })
}

fn read_eyes(mesh: &mut FaceMesh, shapes: &mut Blendshapes, crop: &RgbImage, rgb: &RgbImage, g: &CropGeom) -> Option<Eyes> {
    use facemesh::blendshape as b;
    let (m, _) = mesh.run(crop).ok()?;
    let (bs, _) = shapes.run(&m).ok()?;
    Some(Eyes {
        mesh_face: m.face,
        blink: [bs[b::EYE_BLINK_LEFT], bs[b::EYE_BLINK_RIGHT]],
        look_down: [bs[b::EYE_LOOK_DOWN_LEFT], bs[b::EYE_LOOK_DOWN_RIGHT]],
        aspect: [m.aspect(&facemesh::EYE_VIEWER_LEFT), m.aspect(&facemesh::EYE_VIEWER_RIGHT)],
        pitch: Some(m.pitch_deg()),
        expression: Some(crate::expression::Expression {
            smile: [bs[b::MOUTH_SMILE_LEFT], bs[b::MOUTH_SMILE_RIGHT]],
            mouth_open: bs[b::JAW_OPEN],
            squint: [bs[b::EYE_SQUINT_LEFT], bs[b::EYE_SQUINT_RIGHT]],
            brows: [bs[b::BROW_INNER_UP], bs[b::BROW_OUTER_UP_LEFT], bs[b::BROW_OUTER_UP_RIGHT]],
        }),
        look: Some({
            let pt = |i: usize| [m.points[i][0], m.points[i][1]];
            let lid = |ids: &[usize; 3]| {
                let n = ids.len() as f32;
                [ids.iter().map(|i| m.points[*i][0]).sum::<f32>() / n, ids.iter().map(|i| m.points[*i][1]).sum::<f32>() / n]
            };
            let eye = |e: &facemesh::EyePoints, iris: usize| crate::expression::EyeLm {
                corners: [pt(e.corners.0), pt(e.corners.1)],
                upper: lid(&e.upper),
                lower: lid(&e.lower),
                iris: pt(iris),
            };
            crate::expression::LookData {
                eyes: [eye(&facemesh::EYE_VIEWER_LEFT, facemesh::IRIS_VIEWER_LEFT), eye(&facemesh::EYE_VIEWER_RIGHT, facemesh::IRIS_VIEWER_RIGHT)],
                cheeks: [[m.points[facemesh::CHEEKS.0][0], m.points[facemesh::CHEEKS.0][2]], [m.points[facemesh::CHEEKS.1][0], m.points[facemesh::CHEEKS.1][2]]],
                blend: [
                    bs[b::EYE_LOOK_IN_LEFT],
                    bs[b::EYE_LOOK_IN_RIGHT],
                    bs[b::EYE_LOOK_OUT_LEFT],
                    bs[b::EYE_LOOK_OUT_RIGHT],
                    bs[b::EYE_LOOK_UP_LEFT],
                    bs[b::EYE_LOOK_UP_RIGHT],
                    bs[b::EYE_LOOK_DOWN_LEFT],
                    bs[b::EYE_LOOK_DOWN_RIGHT],
                ],
            }
        }),
        eye_sharp: eye_sharpness(rgb, g, &m),
    })
}

/// Fill in a face's light and sharpness. `rgb` is the full-size stored
/// preview, `small` the upright shared downscale, `o` the orientation.
/// An image's linear brightness per pixel, with its total.
struct Lin {
    w: u32,
    h: u32,
    px: Vec<f32>,
    total: f64,
}

impl Lin {
    fn of(img: &RgbImage) -> Lin {
        let px: Vec<f32> = img.pixels().map(|p| linear(luma8(p))).collect();
        let total = px.iter().map(|v| *v as f64).sum();
        Lin { w: img.width(), h: img.height(), px, total }
    }
}

/// A channel at or above this (of 255) counts as clipped for [`Face::clip_any`]: 250 is a level a sensor's highlight reaches only when
/// it is burnt out, and the preview's JPEG rounding does not take a clipped channel below it.
pub const CLIP_LEVEL: u8 = 250;

/// The share of `img`'s pixels with any channel at or above [`CLIP_LEVEL`].
pub fn clipped_share(img: &RgbImage) -> f32 {
    let n = img.width() as u64 * img.height() as u64;
    if n == 0 {
        return 0.0;
    }
    let clipped = img.pixels().filter(|p| p.0.iter().any(|c| *c >= CLIP_LEVEL)).count() as u64;
    (clipped as f64 / n as f64) as f32
}

fn measure_face(face: &mut Face, rgb: &RgbImage, small: &Lin, o: u32) {
    let stored = rect_to_stored(&face.rect, o);
    let (x, y, w, h) = px_rect(&stored, rgb.width(), rgb.height());
    if w < 8 || h < 8 {
        return;
    }
    let crop = imageops::crop_imm(rgb, x, y, w, h).to_image();
    face.clip_any = Some(clipped_share(&crop));

    // Sharpness: the face box at the 1000 x 1000 grid's scale.
    let (gw, gh) = (
        ((w as f64 * 1000.0 / rgb.width() as f64).round() as u32).max(1),
        ((h as f64 * 1000.0 / rgb.height() as f64).round() as u32).max(1),
    );
    let gray = imageops::grayscale(&crop);
    face.sharp = crate::sharpness_of(&imageops::resize(&gray, gw, gh, imageops::FilterType::Triangle)).map(|s| s.overall);

    // Light: the crop at most FACE_CROP_PX, upright, its central part.
    let s = (FACE_CROP_PX as f32 / w.max(h) as f32).min(1.0);
    let lit = imageops::resize(&crop, ((w as f32 * s).round() as u32).max(1), ((h as f32 * s).round() as u32).max(1), imageops::FilterType::Triangle);
    let lit = upright(lit, o);
    let (cw, ch) = (lit.width(), lit.height());
    let inner = Rect { x1: 0.0, y1: 0.0, x2: 1.0, y2: 1.0 }.shrunk(FACE_INNER);
    let (ix, iy, iw, ih) = px_rect(&inner, cw, ch);
    if iw < 4 || ih < 4 {
        return;
    }
    // The nose, as a fraction of the face box; the box's middle without it.
    let (nx, ny) = face
        .landmarks
        .map(|lm| ((lm[2].0 - face.rect.x1) / face.rect.width().max(1e-6), (lm[2].1 - face.rect.y1) / face.rect.height().max(1e-6)))
        .unwrap_or((0.5, 0.5));
    let (split_x, split_y) = ((nx.clamp(0.0, 1.0) * cw as f32) as u32, (ny.clamp(0.0, 1.0) * ch as f32) as u32);
    // Light spread is judged on SPREAD_BLOCKS x SPREAD_BLOCKS block means, so
    // the eyes, brows and nostrils (small, dark) average out and what is left
    // is how the light falls across the face.
    let nb = SPREAD_BLOCKS.min(iw).min(ih) as usize;
    let mut blocks = vec![(0f64, 0u32); nb * nb];
    let (mut n, mut sum8, mut sum_lin) = (0usize, 0f64, 0f64);
    let (mut l, mut r, mut tp, mut bt) = ((0f64, 0u32), (0f64, 0u32), (0f64, 0u32), (0f64, 0u32));
    for yy in iy..iy + ih {
        for xx in ix..ix + iw {
            let v = luma8(lit.get_pixel(xx, yy));
            let li = linear(v);
            n += 1;
            sum8 += v as f64;
            sum_lin += li as f64;
            let b = &mut blocks[((yy - iy) as usize * nb / ih as usize) * nb + (xx - ix) as usize * nb / iw as usize];
            b.0 += li as f64;
            b.1 += 1;
            let side = if xx < split_x { &mut l } else { &mut r };
            side.0 += li as f64;
            side.1 += 1;
            let half = if yy < split_y { &mut tp } else { &mut bt };
            half.0 += li as f64;
            half.1 += 1;
        }
    }
    let mean_lin = sum_lin / n as f64;
    face.luma = Some((sum8 / n as f64) as f32);
    let mut means: Vec<f32> = blocks.iter().filter(|b| b.1 > 0).map(|b| (b.0 / b.1 as f64) as f32).collect();
    means.sort_by(|a, b| a.total_cmp(b));
    let pct = |p: f32| means[((means.len() - 1) as f32 * p).round() as usize];
    face.spread_ev = Some(stops(pct(0.9), pct(0.1)));
    // A half with under a tenth of the central part (a profile's far side) is
    // too small to compare.
    let min_half = (n / 10).max(1) as u32;
    let mean = |s: (f64, u32)| (s.0 / s.1 as f64) as f32;
    if l.1 >= min_half && r.1 >= min_half {
        face.left_right_ev = Some(stops(mean(l), mean(r)));
    }
    if tp.1 >= min_half && bt.1 >= min_half {
        face.top_bottom_ev = Some(stops(mean(tp), mean(bt)));
    }

    // The rest of the frame: every pixel of the downscale outside the face box.
    let (fx, fy, fw, fh) = px_rect(&face.rect, small.w, small.h);
    let mut inside = 0f64;
    for yy in fy..fy + fh {
        let row = &small.px[(yy * small.w + fx) as usize..][..fw as usize];
        inside += row.iter().map(|v| *v as f64).sum::<f64>();
    }
    let rn = (small.w as u64 * small.h as u64).saturating_sub(fw as u64 * fh as u64);
    let rest = small.total - inside;
    if rn as f64 >= 0.05 * (small.w as f64 * small.h as f64) {
        face.vs_rest_ev = Some(stops(mean_lin as f32, (rest / rn as f64) as f32));
    }
}

/// For the `subjects_probe` example: decode `path`'s preview through the
/// analysis decode's guards and measure its subjects, with the decode's and
/// each stage's milliseconds. Not used by the app.
#[doc(hidden)]
pub fn subjects_probe(path: &str) -> Option<(Option<Subjects>, f64, StageMs)> {
    let canon = storylight_ingest::pathkey::from_path(Path::new(path));
    let t = Instant::now();
    let rgb = crate::guarded_decode(&canon, crate::preview_full_rgb_inner)?;
    let decode_ms = ms(t);
    let (s, st) = measure_timed(&canon, &rgb);
    Some((s, decode_ms, st))
}

/// For the probe: how many session pairs the detectors have open.
#[doc(hidden)]
pub fn sessions_open() -> usize {
    detectors().map(|d| d.opened()).unwrap_or(0)
}

/// The search tags the detections give: `person` (one or more people),
/// `people` (two or more), `face` (one or more faces), `no-people` (the
/// detectors ran and found nobody). The tags about people come only from the
/// person model: without it a frame is tagged `face` or nothing.
pub fn tags_of(s: &Subjects) -> Vec<String> {
    let mut t = Vec::new();
    match s.persons.len() {
        _ if !s.persons_searched => {}
        // A face is a person even when the person box was missed (a hat brim, dark clothes).
        0 if !s.faces.is_empty() => t.push("person"),
        0 => t.push("no-people"),
        1 => t.push("person"),
        _ => {
            t.push("person");
            t.push("people");
        }
    }
    if !s.faces.is_empty() {
        t.push("face");
    }
    let mut t: Vec<String> = t.into_iter().map(str::to_string).collect();
    for tag in expression_tags_of(s) {
        if !t.contains(&tag) {
            t.push(tag);
        }
    }
    t
}

/// The tags the faces' expressions give (#788): `smiling` and `eyes-closed`, each once, when any face the eye models
/// read has it. Only the words checked against real faces are tags (`crate::expression::SHIPPED_WORDS`); the others
/// show as numbers in the Analysis rows. Worked out here from the stored numbers.
pub fn expression_tags_of(s: &Subjects) -> Vec<String> {
    let mut t: Vec<String> = Vec::new();
    for e in s.faces.iter().filter_map(|f| f.eyes.as_ref()) {
        for w in crate::expression::shipped_words(e) {
            let tag = w.replace(' ', "-");
            if !t.contains(&tag) {
                t.push(tag);
            }
        }
    }
    t
}

/// The search tags the objects give, each once, most confident class first:
/// `animal` ahead of the class of an animal (`animal`, `zebra`), then the
/// class (`car`, `tie`, `wine-glass`).
pub fn object_tags_of(s: &Subjects) -> Vec<String> {
    let mut t: Vec<String> = Vec::new();
    let mut add = |tag: &str| {
        if !t.iter().any(|x| x == tag) {
            t.push(tag.to_string());
        }
    };
    for o in &s.objects {
        if o.animal {
            add("animal");
        }
        add(&o.class);
    }
    t
}

#[cfg(test)]
mod pool_tests {
    use super::*;
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    fn pool() -> Arc<Pool<u32>> {
        Arc::new(Pool::new(2, 1))
    }
    fn done<T>(l: &Lent<T>) -> bool {
        matches!(l, Lent::Done(_))
    }

    /// QLT-42: a caller whose reopen fails after another's run panicked must not leave the others waiting. Two callers wait for a pair
    /// that is lent out; its run panics (the slot is freed, nothing exists any more); each waiter tries to open, fails, and gives up.
    #[test]
    fn waiters_all_give_up_when_the_only_pair_panics_and_a_reopen_fails() {
        let p = pool();
        let (held_tx, held_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let holder = {
            let p = p.clone();
            std::thread::spawn(move || {
                p.lend(false, || Err("no".to_string()), |_| {
                    held_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                    panic!("the run blew up");
                })
            })
        };
        held_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // The pair is lent and the pool may open one more: make that open slow and failing so both waiters pile up first.
        let (res_tx, res_rx) = mpsc::channel();
        for _ in 0..2 {
            let (p, tx) = (p.clone(), res_tx.clone());
            std::thread::spawn(move || {
                let r = p.lend(false, || { std::thread::sleep(Duration::from_millis(150)); Err("no".to_string()) }, |_| ());
                tx.send(matches!(r, Lent::NoPair)).unwrap();
            });
        }
        std::thread::sleep(Duration::from_millis(400)); // both have tried (and failed) to open a second pair, and wait for the first
        go_tx.send(()).unwrap();
        assert!(matches!(holder.join().unwrap(), Lent::Panicked));
        for _ in 0..2 {
            assert_eq!(res_rx.recv_timeout(Duration::from_secs(5)).expect("a waiter was left waiting for ever"), true, "and each is told there is no pair");
        }
        assert_eq!(p.opened(), 0);
    }

    /// #667: a measuring call stopped between frames leaves no detector pair lent out. Each frame's pair goes back when the frame ends, so
    /// after the stop the next lender (a user action, urgent) gets one at once instead of waiting for a pair that never comes back.
    #[test]
    fn a_stopped_measure_pass_leaves_no_pair_lent() {
        let p = pool();
        let begun = std::sync::atomic::AtomicUsize::new(0);
        let paths: Vec<std::path::PathBuf> = (0..6).map(|i| std::path::PathBuf::from(format!("c:/x/IMG_{i}.CR3"))).collect();
        let p2 = p.clone();
        let (out, stopped) = crate::measure_many_with(
            &paths,
            2,
            |_path| {
                let _ = p2.lend(false, || Ok(0u32), |_| {
                    begun.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(40)); // the frame is being detected: the pair is lent
                });
                Default::default()
            },
            &|| begun.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        );
        assert!(stopped && out.iter().filter(|m| m.is_some()).count() == 2, "the pass stopped after the two frames in flight");
        let (tx, rx) = mpsc::channel();
        let p3 = p.clone();
        std::thread::spawn(move || {
            let r = p3.lend(true, || Ok(0u32), |_| ());
            tx.send(done(&r)).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_secs(5)).expect("the next lender was left waiting for a pair that never came back"));
    }

    /// QLT-43: a pair that comes back while another caller is opening a second one (which fails) is taken, not waited past.
    #[test]
    fn a_pair_returned_during_a_failing_open_is_used() {
        let p = pool();
        let (held_tx, held_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let holder = {
            let p = p.clone();
            std::thread::spawn(move || {
                p.lend(false, || Err("no".to_string()), |_| {
                    held_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                })
            })
        };
        held_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let (res_tx, res_rx) = mpsc::channel();
        {
            let (p, tx) = (p.clone(), res_tx);
            std::thread::spawn(move || {
                // slow and failing: the holder gives its pair back while this is still opening
                let r = p.lend(false, || { std::thread::sleep(Duration::from_millis(300)); Err("no".to_string()) }, |v| *v);
                tx.send(done(&r)).unwrap();
            });
        }
        std::thread::sleep(Duration::from_millis(80));
        go_tx.send(()).unwrap();
        assert!(done(&holder.join().unwrap()));
        assert_eq!(res_rx.recv_timeout(Duration::from_secs(5)).expect("the caller waited past a free pair"), true);
    }

    /// #535: an action that waits for the pair is served at the chore's next item boundary, not after the whole chore. A holder has
    /// the only pair; a background caller and then an urgent one wait; the holder gives it back: the urgent one runs FIRST, even
    /// though the background one asked earlier.
    #[test]
    fn an_urgent_caller_gets_the_returned_pair_before_a_background_one_that_waited_longer() {
        let p = Arc::new(Pool::new(1, 7u32));
        let (held_tx, held_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let holder = {
            let p = p.clone();
            std::thread::spawn(move || {
                p.lend(false, || Err("no".to_string()), |_| {
                    held_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                })
            })
        };
        held_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let order = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
        let spawn = |urgent: bool, name: &'static str| {
            let (p, order) = (p.clone(), order.clone());
            std::thread::spawn(move || {
                p.lend(urgent, || Err("no".to_string()), |_| order.lock().unwrap().push(name));
            })
        };
        let chore = spawn(false, "chore");
        std::thread::sleep(Duration::from_millis(150)); // the chore is waiting
        let action = spawn(true, "action");
        std::thread::sleep(Duration::from_millis(150)); // and so is the action
        go_tx.send(()).unwrap();
        assert!(done(&holder.join().unwrap()));
        action.join().unwrap();
        chore.join().unwrap();
        assert_eq!(*order.lock().unwrap(), vec!["action", "chore"], "the action went first");
        assert_eq!(p.opened(), 1);
    }

    /// An urgent caller that gets no pair (nothing exists and the open fails) must not leave background callers standing aside.
    #[test]
    fn a_background_caller_is_not_held_by_an_urgent_one_that_gave_up() {
        let p = Arc::new(Pool::new(1, 1u32));
        // A panicking run frees its slot, so nothing exists any more.
        assert!(matches!(p.lend(false, || Err("no".to_string()), |_| -> () { panic!("x") }), Lent::Panicked));
        assert!(matches!(p.lend(true, || Err("no".to_string()), |_| ()), Lent::NoPair));
        assert!(matches!(p.lend(false, || Err("no".to_string()), |_| ()), Lent::NoPair), "and does not wait for ever");
        assert!(matches!(p.lend(false, || Ok(5), |v| *v), Lent::Done(5)), "a later open works");
    }

    #[test]
    fn a_pair_is_opened_only_when_all_are_busy_and_counted() {
        let p = pool();
        assert!(done(&p.lend(false, || Err("must not open".to_string()), |_| ())), "a free one is used first");
        assert_eq!(p.opened(), 1);
    }
}

#[cfg(test)]
mod tests {
    /// #833: the share of a crop's pixels with ANY channel at 250 or more: red alone counts, 249 in every channel does not.
    #[test]
    fn the_clipped_share_counts_a_pixel_when_any_channel_is_at_the_top() {
        let mut img = image::RgbImage::from_pixel(10, 10, image::Rgb([200, 150, 120]));
        assert_eq!(super::clipped_share(&img), 0.0);
        for i in 0..54u32 {
            img.put_pixel(i % 10, i / 10, image::Rgb([255, 190, 170])); // skin clipped in red only
        }
        assert!((super::clipped_share(&img) - 0.54).abs() < 1e-6, "{}", super::clipped_share(&img));
        let near = image::RgbImage::from_pixel(10, 10, image::Rgb([249, 249, 249]));
        assert_eq!(super::clipped_share(&near), 0.0, "249 in every channel is not clipped");
        let blue = image::RgbImage::from_pixel(4, 4, image::Rgb([10, 10, 250]));
        assert_eq!(super::clipped_share(&blue), 1.0, "any channel counts");
        assert_eq!(super::clipped_share(&image::RgbImage::new(0, 0)), 0.0);
    }

    use super::*;

    #[test]
    fn orientation_maps_round_trip_through_the_rotations() {
        // A point near the stored image's top-left corner, for each rotation:
        // rotating the image then mapping back must land on the same point.
        let img = RgbImage::from_fn(40, 20, |x, y| image::Rgb([x as u8, y as u8, 0]));
        for o in [1, 3, 6, 8] {
            let up = upright(img.clone(), o);
            for (x, y) in [(3u32, 2u32), (37, 15), (20, 10)] {
                // Find where pixel (x, y) went.
                let (ux, uy) = up.enumerate_pixels().find(|(_, _, p)| p.0[0] == x as u8 && p.0[1] == y as u8).map(|(a, b, _)| (a, b)).unwrap();
                let (u, v) = ((ux as f32 + 0.5) / up.width() as f32, (uy as f32 + 0.5) / up.height() as f32);
                let (sx, sy) = to_stored(u, v, o);
                assert!((sx * 40.0 - (x as f32 + 0.5)).abs() < 1e-3 && (sy * 20.0 - (y as f32 + 0.5)).abs() < 1e-3, "o={o} ({x},{y}) -> ({sx},{sy})");
            }
        }
    }

    #[test]
    fn box_down_averages_each_block() {
        // 5 x 2, k = 2: two blocks, the fifth column dropped.
        let img = RgbImage::from_fn(5, 2, |x, y| image::Rgb([(x * 10 + y) as u8, 100, if x == 4 { 255 } else { 0 }]));
        let d = box_down(&img, 2);
        assert_eq!((d.width(), d.height()), (2, 1));
        // Block 0: x 0,1 y 0,1 -> (0+1+10+11)/4 = 5.5 -> 6.
        assert_eq!(d.get_pixel(0, 0).0, [6, 100, 0]);
        assert_eq!(d.get_pixel(1, 0).0, [26, 100, 0]);
    }

    #[test]
    fn tags_name_people_faces_and_nobody() {
        let p = Person { rect: Rect { x1: 0.0, y1: 0.0, x2: 0.5, y2: 0.5 }, score: 0.9, blown: None };
        let mut s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: vec![], tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 };
        assert_eq!(tags_of(&s), ["no-people"]);
        s.persons.push(p.clone());
        assert_eq!(tags_of(&s), ["person"]);
        s.persons.push(p);
        assert_eq!(tags_of(&s), ["person", "people"]);
    }

    /// #788 F3: a sharp eye patch reads far higher than the same patch blurred, a small eye reads nothing, and the crop
    /// geometry maps the mesh's eye into the right place of the preview.
    #[test]
    fn eye_sharpness_tells_a_sharp_eye_from_a_blurred_one() {
        // A 600 px preview of fine stripes with a dark "iris" disc on each eye; the geometry puts the 256 px crop's
        // centre at (300, 300) with size 256, so crop px = preview px - (172, 172).
        let make = |blur: bool| {
            let mut img = RgbImage::from_fn(600, 600, |x, y| {
                let v = if (x / 2 + y / 2) % 2 == 0 { 200u8 } else { 60u8 };
                image::Rgb([v, v, v])
            });
            if blur {
                img = imageops::blur(&img, 3.0);
            }
            img
        };
        let mut points = vec![[0.0f32; 3]; 478];
        for (e, x0) in [(&facemesh::EYE_VIEWER_LEFT, 70.0f32), (&facemesh::EYE_VIEWER_RIGHT, 150.0)] {
            points[e.corners.0] = [x0, 100.0, 0.0];
            points[e.corners.1] = [x0 + 40.0, 100.0, 0.0];
        }
        let mesh = facemesh::Mesh { points, face: 1.0 };
        let g = CropGeom { cx: 300.0, cy: 300.0, size: 256.0, angle: 0.0 };
        let sharp = eye_sharpness(&make(false), &g, &mesh).expect("big enough eyes");
        let soft = eye_sharpness(&make(true), &g, &mesh).expect("big enough eyes");
        assert!(sharp[0] > soft[0] * 3.0 && sharp[1] > soft[1] * 3.0, "{sharp:?} vs {soft:?}");
        // Eyes 10 px across in the preview are too small to read.
        let g_small = CropGeom { cx: 300.0, cy: 300.0, size: 64.0, angle: 0.0 };
        assert_eq!(eye_sharpness(&make(false), &g_small, &mesh), None);
        // The mapping: the crop's centre pixel is the geometry's centre, and a turn of a quarter turn sends +u down.
        let (x, y) = g.to_image(128.0, 128.0);
        assert!((x - 300.0).abs() < 1e-3 && (y - 300.0).abs() < 1e-3);
        let turned = CropGeom { angle: std::f32::consts::FRAC_PI_2, ..g };
        let (x, y) = turned.to_image(138.0, 128.0);
        assert!((x - 300.0).abs() < 1e-3 && (y - 310.0).abs() < 1e-3, "({x}, {y})");
    }

    /// #788: the expression tags come from any face the eye models read, each once; only the checked words are tags.
    #[test]
    fn expression_tags_come_from_any_read_face_each_once() {
        use crate::expression::{test_look, Expression};
        let face_with = |x: Option<Expression>, g: Option<crate::expression::LookData>| Face {
            rect: Rect { x1: 0.4, y1: 0.2, x2: 0.5, y2: 0.35 },
            score: 0.9,
            landmarks: None,
            tiled: false,
            px: (800, 800),
            luma: None,
            vs_rest_ev: None,
            spread_ev: None,
            left_right_ev: None,
            top_bottom_ev: None,
            clip_any: None,
            sharp: None,
            eyes: Some(Eyes { mesh_face: 0.99, blink: [0.05; 2], look_down: [0.0; 2], aspect: [0.3; 2], pitch: Some(0.0), expression: x, look: g, eye_sharp: None }),
        };
        let smile = Expression { smile: [0.8; 2], mouth_open: 0.0, squint: [0.0; 2], brows: [0.9; 3] };
        let neutral = Expression { smile: [0.0; 2], mouth_open: 0.0, squint: [0.0; 2], brows: [0.0; 3] };
        let away = test_look(0.0, 0.3, 0.0);
        let ahead = test_look(0.0, 0.0, 0.0);
        let s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: vec![face_with(Some(smile.clone()), Some(away)), face_with(Some(smile), Some(ahead.clone())), face_with(Some(neutral), None)], tiled: false, persons_searched: false, objects: vec![], eye_cap: 20 };
        // Brows raised and a look at the camera are measured but not tags (they did not read right on real faces).
        assert_eq!(expression_tags_of(&s), ["smiling"]);
        assert_eq!(tags_of(&s), ["face", "smiling"]);
        let none = Subjects { faces: vec![face_with(None, None)], ..s };
        assert!(expression_tags_of(&none).is_empty(), "a record from before expressions has no such tags");
    }

    /// Without the person model, a frame isn't tagged as having nobody in it
    /// (it wasn't looked for), and its faces still tag it.
    #[test]
    fn without_the_person_model_people_tags_are_absent_not_no_people() {
        let face = Face {
            rect: Rect { x1: 0.4, y1: 0.2, x2: 0.5, y2: 0.35 },
            score: 0.9,
            landmarks: None,
            tiled: false,
            px: (800, 800),
            luma: None,
            vs_rest_ev: None,
            spread_ev: None,
            left_right_ev: None,
            top_bottom_ev: None,
            clip_any: None,
            sharp: None,
            eyes: None,
        };
        let mut s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: vec![], tiled: false, persons_searched: false, objects: vec![], eye_cap: 20 };
        assert!(tags_of(&s).is_empty());
        s.faces.push(face);
        assert_eq!(tags_of(&s), ["face"]);
        // A record from before the person model was optional was made with it.
        let old: Subjects = serde_json::from_str(r#"{"models":"m","provider":"cpu","preview_px":[10,10],"persons":[],"faces":[],"tiled":false}"#).unwrap();
        assert!(old.persons_searched);
        assert_eq!(tags_of(&old), ["no-people"]);
        assert!(old.objects.is_empty());
    }

    fn person_at(x1: f32, y1: f32, x2: f32, y2: f32) -> Person {
        Person { rect: Rect { x1, y1, x2, y2 }, score: 0.9, blown: None }
    }

    /// #640: a person box scoring 0.10 to 0.39 is kept when it is large (the Witchy frames tagged
    /// no-people), and not when it is small; the old floors stand for the rest.
    #[test]
    fn a_large_low_scoring_person_box_is_kept_a_small_one_is_not() {
        assert!(keeps_person(0.30, 0.17), "0.30 in 17% of the frame");
        assert!(!keeps_person(0.30, 0.05), "a small low box is a prop, as before");
        assert!(!keeps_person(0.20, 0.30), "under the lower floor");
        assert!(keeps_person(0.45, 0.02) && !keeps_person(0.45, 0.005), "the old small-box rule");
        assert!(keeps_person(0.65, 0.001), "a sure small person");
    }

    /// #640: an animal box mostly inside a person box is dropped (a costume, a hat); one beside
    /// the person, or a thing the person holds, stays.
    #[test]
    fn an_animal_inside_a_person_is_dropped_a_thing_or_a_beside_animal_stays() {
        let persons = [person_at(0.2, 0.2, 0.6, 0.9)];
        let at = |class: &str, animal: bool, r: (f32, f32, f32, f32)| Object { class: class.into(), animal, rect: Rect { x1: r.0, y1: r.1, x2: r.2, y2: r.3 }, score: 0.9 };
        let kept = drop_costume_animals(
            vec![
                at("bird", true, (0.3, 0.2, 0.5, 0.4)),   // the hat: inside
                at("dog", true, (0.5, 0.5, 0.7, 0.7)),    // half in, half out: dropped at 50%
                at("horse", true, (0.7, 0.3, 0.95, 0.9)), // beside the person
                at("wine-glass", false, (0.3, 0.4, 0.4, 0.5)), // held
            ],
            &persons,
        );
        let names: Vec<&str> = kept.iter().map(|o| o.class.as_str()).collect();
        assert_eq!(names, ["horse", "wine-glass"], "{names:?}");
    }

    /// #640: a face with no person box is still a person.
    #[test]
    fn a_face_without_a_person_box_tags_person() {
        let face = Face {
            rect: Rect { x1: 0.4, y1: 0.2, x2: 0.5, y2: 0.35 },
            score: 0.9,
            landmarks: None,
            tiled: false,
            px: (800, 800),
            luma: None,
            vs_rest_ev: None,
            spread_ev: None,
            left_right_ev: None,
            top_bottom_ev: None,
            clip_any: None,
            sharp: None,
            eyes: None,
        };
        let s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: vec![face], tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 };
        assert_eq!(tags_of(&s), ["person", "face"]);
    }

    /// #713: eyes are read on up to 20 faces, not 6. A record made under the old cap of 6, with more faces to read
    /// than that, is measured again; one with 6 or fewer, or one made under the new cap, is not. A record from
    /// before the field says 6.
    #[test]
    fn a_record_read_under_the_old_cap_of_six_is_measured_again_only_if_faces_were_left_unread() {
        assert_eq!(MAX_EYE_FACES, 20);
        let face = |h: u32| Face {
            rect: Rect { x1: 0.1, y1: 0.1, x2: 0.2, y2: 0.2 },
            score: 0.9,
            landmarks: Some([(0.1, 0.1); 5]),
            tiled: false,
            px: (h, h),
            luma: None,
            vs_rest_ev: None,
            spread_ev: None,
            left_right_ev: None,
            top_bottom_ev: None,
            clip_any: None,
            sharp: None,
            eyes: None,
        };
        let with = |n: usize, h: u32, cap: usize| Subjects { models: "yunet+facemesh_v2@x+rules7".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: (0..n).map(|_| face(h)).collect(), tiled: false, persons_searched: true, objects: vec![], eye_cap: cap };
        assert!(with(9, 200, 6).eyes_capped(), "9 faces to read, 6 let through");
        assert!(!with(6, 200, 6).eyes_capped(), "6 faces: all were read");
        assert!(!with(9, 30, 6).eyes_capped(), "9 faces but too small to read: nothing was left unread");
        assert!(!with(9, 200, 20).eyes_capped(), "made under the cap of 20");
        assert!(!with(25, 200, 20).eyes_capped(), "25 faces under the cap of 20: it does not loop");
        // a record written before the field existed
        let mut json = serde_json::to_value(with(9, 200, 6)).unwrap();
        json.as_object_mut().unwrap().remove("eye_cap");
        let old: Subjects = serde_json::from_value(json).unwrap();
        assert_eq!(old.eye_cap, 6);
        assert!(old.eyes_capped());
    }

    fn object(class: &str, animal: bool, score: f32) -> Object {
        Object { class: class.into(), animal, rect: Rect { x1: 0.1, y1: 0.1, x2: 0.4, y2: 0.4 }, score }
    }

    /// #517 (JW 161): an animal is kept from 0.75, the bar every other object has.
    #[test]
    fn an_animal_needs_075_like_everything_else() {
        let (animal, thing) = (OBJECT_CLASSES.iter().find(|c| c.2).unwrap().0, OBJECT_CLASSES.iter().find(|c| !c.2).unwrap().0);
        assert_eq!((object_threshold(animal), object_threshold(thing)), (0.75, 0.75));
        assert_eq!(ANIMAL_THRESHOLD, THING_THRESHOLD);
    }

    /// An animal is tagged `animal` and its class; every tag appears once,
    /// ordered by the most confident object.
    #[test]
    fn animals_get_animal_and_their_class_and_other_objects_just_theirs() {
        let mut s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: vec![], tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 };
        assert!(object_tags_of(&s).is_empty());
        s.objects = vec![object("zebra", true, 0.9), object("tie", false, 0.8), object("zebra", true, 0.7), object("giraffe", true, 0.6)];
        assert_eq!(object_tags_of(&s), ["animal", "zebra", "tie", "giraffe"]);
        // Objects don't change the people tags.
        assert_eq!(tags_of(&s), ["no-people"]);
    }

    /// The model set: the face model alone is a supported configuration, the
    /// person and eye models each switch on what they add, and the tiled pass
    /// gets a trigger that needs no person model.
    #[test]
    fn the_face_model_alone_is_a_model_set() {
        let dir = std::env::temp_dir().join(format!("sl-modelset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(YUNET_FILE), b"x").unwrap();
        let any = |_: &Path, _: &str| Ok(());
        let alone = ModelSet::in_dir_with(&dir, &any);
        assert_eq!((alone.person, alone.eyes), (false, false));
        assert_eq!(alone.tile_trigger(), TileTrigger::NoFace);
        std::fs::write(dir.join(FACEMESH_FILE), b"x").unwrap();
        assert!(!ModelSet::in_dir_with(&dir, &any).eyes, "both eye models are needed");
        std::fs::write(dir.join(BLENDSHAPES_FILE), b"x").unwrap();
        std::fs::write(dir.join(RTDETR_FILE), b"x").unwrap();
        let all = ModelSet::in_dir_with(&dir, &any);
        assert_eq!((all.person, all.eyes), (true, true));
        assert_eq!(all.tile_trigger(), TileTrigger::PersonWithoutFace);
        let _ = std::fs::remove_dir_all(&dir);

        assert!(TileTrigger::NoFace.wants_tiles(0, 0));
        assert!(!TileTrigger::NoFace.wants_tiles(0, 1));
        assert!(!TileTrigger::PersonWithoutFace.wants_tiles(0, 0));
        assert!(TileTrigger::PersonWithoutFace.wants_tiles(1, 0));
    }

    /// #370: a pool that could not lend a session is not the frame's failure; a run that failed or panicked is.
    #[test]
    fn only_a_run_that_failed_on_the_frame_is_the_frames_failure() {
        let kind = |l: Lent<anyhow::Result<u8>>| match run_outcome(l) {
            Ok(_) => "ok",
            Err(Outcome::Failed) => "failed",
            Err(Outcome::Unavailable) => "unavailable",
            Err(Outcome::Measured(_)) => unreachable!(),
        };
        assert_eq!(kind(Lent::Done(Ok(1))), "ok");
        assert_eq!(kind(Lent::Done(Err(anyhow::anyhow!("model error")))), "failed");
        assert_eq!(kind(Lent::Panicked), "failed");
        assert_eq!(kind(Lent::NoPair), "unavailable");
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-models371-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// #371: the search list is the program's folder, the user's, and (from a cargo `target`) the repo root: never a folder
    /// further up, which another account on the machine may have made.
    #[test]
    fn the_models_search_list_stops_short_of_the_drive_root() {
        let user = PathBuf::from(r"C:\Users\user\AppData\Roaming\Storylight\models");
        let installed = Path::new(r"C:\Program Files\Storylight\storylight.exe");
        assert_eq!(search_list(None, Some(installed), user.clone()), [PathBuf::from(r"C:\Program Files\Storylight\models"), user.clone()]);
        let dev = Path::new(r"C:\code\storylight\target\debug\deps\storylight_library-abc.exe");
        assert_eq!(
            search_list(None, Some(dev), user.clone()),
            [PathBuf::from(r"C:\code\storylight\target\debug\deps\models"), user.clone(), PathBuf::from(r"C:\code\storylight\models")]
        );
        // an environment folder is searched alone
        assert_eq!(search_list(Some(r"D:\m"), Some(dev), user), [PathBuf::from(r"D:\m")]);
    }

    /// FPA 4175 (a): a test binary of a git worktree (`target\\<profile>\\deps`, `.git` a file naming the main checkout's `.git\\worktrees\\<name>`) also searches
    /// the main checkout's `models`, last. Nothing else changes: the main checkout itself (its `.git` is a folder), a program that is not a test binary,
    /// and a folder with no `.git` get the list they had.
    #[test]
    fn a_worktrees_test_binary_also_searches_the_main_checkouts_models() {
        let root = scratch("worktree");
        let (main, wt) = (root.join("main"), root.join("wt").join("fix"));
        std::fs::create_dir_all(main.join(".git").join("worktrees").join("fix")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let gitdir = main.join(".git").join("worktrees").join("fix");
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        let user = root.join("user");
        let test_exe = wt.join("target").join("debug").join("deps").join("storylight_library-abc.exe");
        let dirs = search_list(None, Some(&test_exe), user.clone());
        assert_eq!(dirs.last(), Some(&main.join("models")), "{dirs:?}");
        assert!(dirs.contains(&wt.join("models")), "the worktree's own folder is still searched, before it");
        // a program built into target\release is not a test binary
        let release = wt.join("target").join("release").join("storylight.exe");
        assert!(!search_list(None, Some(&release), user.clone()).contains(&main.join("models")));
        // the main checkout has a .git FOLDER: nothing to add
        let in_main = main.join("target").join("debug").join("deps").join("t.exe");
        assert_eq!(search_list(None, Some(&in_main), user.clone()), [main.join("target").join("debug").join("deps").join("models"), user.clone(), main.join("models")]);
        // an environment folder is still searched alone
        assert_eq!(search_list(Some("D:/m"), Some(&test_exe), user), [PathBuf::from("D:/m")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// FPA 4175 (a): the shared copy is checked like any other: a wrong-content copy in the main checkout is skipped.
    #[test]
    fn the_main_checkouts_copy_is_sha_checked_like_any_other() {
        let root = scratch("sharedsha");
        let main_models = root.join("main").join("models");
        std::fs::create_dir_all(&main_models).unwrap();
        std::fs::write(main_models.join(YUNET_FILE), b"planted, not the face model").unwrap();
        assert!(find_in(&[main_models.clone()], YUNET_FILE, &check_known).is_none(), "the face model's known hash refuses it");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// FPA 4175 (b): with models required, a lookup that finds none FAILS (the GPU rule's twin); without, it is the skip it was; a test that chose its own
    /// models folder is never failed; and the value is read like STORYLIGHT_REQUIRE_GPU's.
    #[test]
    fn a_missing_model_fails_the_run_when_models_are_required() {
        let dirs = [PathBuf::from("X:/models")];
        refuse_skip(false, false, "the face model", &dirs);
        refuse_skip(true, true, "the face model", &dirs);
        assert!(required_in(Some("1")) && !required_in(Some("0")) && !required_in(Some("")) && !required_in(None));
        let failed = std::panic::catch_unwind(|| refuse_skip(true, false, "the face model", &[PathBuf::from("X:/models")]));
        let why = *failed.expect_err("required and missing: a failure").downcast::<String>().unwrap();
        assert!(why.contains("STORYLIGHT_REQUIRE_MODELS") && why.contains("the face model") && why.contains("X:/models"), "{why}");
    }

    /// #371: a models folder planted above the program is not found.
    #[test]
    fn a_models_folder_above_the_program_is_not_searched() {
        let root = scratch("planted");
        std::fs::create_dir_all(root.join("models")).unwrap();
        std::fs::write(root.join("models").join(YUNET_FILE), b"planted").unwrap();
        let exe = root.join("a").join("b").join("app.exe");
        let dirs = search_list(None, Some(&exe), root.join("user"));
        assert!(find_in(&dirs, YUNET_FILE, &|_, _| Ok(())).is_none(), "{dirs:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #371: a copy with the wrong hash is skipped, in whatever folder it is, and the next folder's right copy is used.
    #[test]
    fn a_model_whose_hash_differs_is_skipped() {
        use sha2::Digest;
        let root = scratch("hash");
        let (bad, good) = (root.join("bad"), root.join("good"));
        for (d, bytes) in [(&bad, &b"tampered"[..]), (&good, &b"hello"[..])] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("m.onnx"), bytes).unwrap();
        }
        let want: String = sha2::Sha256::digest(b"hello").iter().map(|b| format!("{b:02x}")).collect();
        let usable = |d: &Path, f: &str| {
            if sha256_hex(&d.join(f))? == want {
                Ok(())
            } else {
                Err(format!("{f} in {}: hash differs", d.display()))
            }
        };
        assert_eq!(find_in(&[bad.clone(), good.clone()], "m.onnx", &usable), Some(good.clone()));
        assert_eq!(find_in(&[bad.clone()], "m.onnx", &usable), None, "only the wrong copy: nothing is found");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #371: the real check refuses a face model with the wrong content, names file and folder, and says "hash differs"; a model's
    /// known hashes are the ones in MODELS.md.
    #[test]
    fn the_real_check_refuses_a_planted_face_model() {
        let root = scratch("real");
        std::fs::write(root.join(YUNET_FILE), b"planted").unwrap();
        let err = check_known(&root, YUNET_FILE).unwrap_err();
        assert!(err.contains(YUNET_FILE) && err.contains(&root.display().to_string()) && err.contains("hash differs"), "{err}");
        assert!(!ModelSet::in_dir(&root).eyes && check_known(&root, "not-a-model.bin").is_ok());
        for f in [YUNET_FILE, RTDETR_FILE, FACEMESH_FILE, BLENDSHAPES_FILE] {
            assert!(storylight_vision::models::known_sha256(f).is_some_and(|h| h.len() == 64), "{f}");
        }
        assert_eq!(storylight_vision::models::known_sha256(YUNET_FILE), Some("8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stops_compare_linear_light() {
        assert!((stops(0.5, 0.25) - 1.0).abs() < 1e-6);
        assert!(stops(0.0, 0.5) < -10.0, "black is many stops down, not infinity");
        // 8-bit 118 is about 18% grey: two stops under 72%.
        assert!((linear(118.0) - 0.18).abs() < 0.01, "{}", linear(118.0));
    }
}

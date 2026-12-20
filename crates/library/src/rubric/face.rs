//! How well the main face is lit and how sharp it is, from the numbers
//! `crate::subjects` measures inside the face box.
//!
//! The face judged is the largest confident one, if it is big enough to judge
//! ([`judged`]); a smaller face (a crowd, a distant figure) is measured and
//! shown but not graded into the frame's issues. A frame with a person and no
//! face found gets no face grade at all.
//!
//! The ends are fitted to the largest face of every frame of the Witchy shoot
//! (1688 faces, outdoors in dappled sun) and an awards ceremony (283,
//! indoors), with the extremes checked by eye on annotated frames; each
//! constant says where it sits. First-pass, not fitted to labels
//! (docs/old/decisions-2026-10.md, 2026-08-29 people and faces in analysis).

use super::{Quantity, Rubric, Score, Unit};
use crate::subjects::{Eyes, Face, Subjects};

/// Linear from 4 at `good` to 0 at `bad` (either direction), flat outside.
fn ramp(x: f64, good: f64, bad: f64) -> Score {
    let t = ((x - good) / (bad - good)).clamp(0.0, 1.0);
    Score::new((4.0 * (1.0 - t)) as f32)
}

/// The smallest face judged, as a share of the frame's SHORT side (the largest
/// face was under it in 5% of Witchy frames, none of the ceremony's). A landscape
/// frame's short side is its height, so this is the share of the height there;
/// a portrait frame has the same bar in pixels, not a higher one (#374). Use
/// [`min_height`] to compare a face's `rect.height()` with it.
pub const MIN_FACE_HEIGHT: f32 = 0.04;

/// [`MIN_FACE_HEIGHT`] of the short side of `s`'s frame, as the share of its height that `rect.height()` is
/// measured in: the same number on a landscape frame, less on a portrait one. A record without a frame size
/// keeps the plain number.
pub fn min_height(s: &Subjects) -> f32 {
    let (w, h) = s.preview_px;
    if w == 0 || h == 0 {
        return MIN_FACE_HEIGHT;
    }
    MIN_FACE_HEIGHT * w.min(h) as f32 / h as f32
}
/// The least confident face judged. YuNet's false faces seen (a hand on the
/// cauldron, 0.67 and 0.72) sat under it; 92% of Witchy's largest faces are
/// above it.
pub const MIN_FACE_SCORE: f32 = 0.75;

/// Face brightness (0..255): 4 between `DARK_GOOD` and `BRIGHT_GOOD`, 0 at
/// `DARK_BAD` and below or `BRIGHT_BAD` and above. The dark end is low on
/// purpose: a well-exposed dark skin tone reads well under mid-grey, so
/// darkness alone must not count against a face; "too dark for its setting" is
/// [`FaceAgainstRest`]'s job. 55 is Witchy's 1st and the ceremony's 1st
/// percentile; the faces under 40 seen were plainly underexposed (a face in
/// deep shade at 26, a dark stage at 13). 215 is above Witchy's 99th
/// percentile (210); the brightest face, 236, was blown by direct sun.
pub const DARK_GOOD: f64 = 55.0;
pub const DARK_BAD: f64 = 25.0;
pub const BRIGHT_GOOD: f64 = 215.0;
pub const BRIGHT_BAD: f64 = 245.0;

/// Face against the rest of the frame, stops: 4 down to `DARKER_GOOD` darker,
/// 0 at `DARKER_BAD` darker. A face brighter than the rest isn't judged here.
/// Witchy's 1st percentile is -1.2, the ceremony's 5th -1.5; the face in shade
/// against bright sky JW described measured -3.6 (`_T1A9609`), and -2.0 was
/// plainly a shaded face against a bright background (`_T1A9194`).
pub const DARKER_GOOD: f64 = -1.5;
pub const DARKER_BAD: f64 = -3.5;

/// Left against right half, stops either way: 4 up to `SIDE_GOOD`, 0 from
/// `SIDE_BAD`. Witchy's 5th to 95th percentile is -1.6 to 0.9 (side light is
/// normal in a forest); the two half-shadowed faces seen measured -2.2 and -2.4.
pub const SIDE_GOOD: f64 = 1.5;
pub const SIDE_BAD: f64 = 3.0;

/// Spread inside the face (90th over 10th percentile of 8 x 8 block means),
/// stops. Witchy's 95th percentile is 3.7, the ceremony's 4.1; the hat-brim
/// shadow and sun-patch faces seen measured 6.6 to 7.2.
pub const SPREAD_GOOD: f64 = 3.5;
pub const SPREAD_BAD: f64 = 7.0;

/// Face sharpness, variance of the Laplacian at the 1000 px grid's scale: 4 at
/// `SHARP_GOOD` and above, 0 at `SHARP_BAD` and below, on a log scale between.
/// It depends on the light and ISO: Witchy's median face is 430, the ceremony's
/// (indoors) 79. The two plainly blurred faces seen measured 6.6 and 9.4, an
/// out-of-focus background face 4.0. Set low so an indoor shoot isn't marked
/// soft wholesale; tentative.
pub const SHARP_GOOD: f64 = 30.0;
pub const SHARP_BAD: f64 = 5.0;

/// The rank's face sharpness sub-score (`crate::rank_parts`): a log ramp from 0
/// at [`SHARP_BAD`] (the plainly blurred faces) to 4 at [`RANK_SHARP_TOP`], the
/// whole-frame rank ramp's top (`rubric::sharpness::SharpnessRamp`), so it
/// keeps separating faces that are all sharp enough to pass [`FaceSharpness`]
/// (Witchy's median face is 430, the ceremony's 79; [`SHARP_GOOD`]'s 30 would
/// flatten both shoots to 4).
pub const RANK_SHARP_TOP: f64 = 800.0;

/// An eye reading is judged only when Face Mesh was at least this sure its crop
/// held a face. In the eye trial (docs/design/eye-state-trial.md) every crop
/// under it was a face turned or tilted too far for the mesh, half hidden, or
/// not a face, and its blink values were noise (0.74 and 0.98 on two non-faces).
pub const MIN_MESH_FACE: f32 = 0.5;

/// Eyes: 4 while the more-closed eye's `eyeBlink` is at most `BLINK_OPEN`, 0
/// from `BLINK_SHUT`, linear between. In the trial's 48 hand-labelled faces
/// the open eyes read 0.01-0.48 and every face read 0.5 or more had its lids
/// down: 11 of 17 closed, and 8 of 11 looking down with the lids lowered
/// (the two read alike, 0.48-0.81; see [`EyesOpen`]).
pub const BLINK_OPEN: f64 = 0.5;
pub const BLINK_SHUT: f64 = 0.7;

/// Share of the face box with ANY channel clipped (`Face::clip_any`, #833): 4 up to `CLIP_GOOD`, 0 from `CLIP_BAD`. Skin clips in red
/// first, so the all-channel "blown" measure and the mean brightness miss a burnt face: JW's blown-out portrait (_T1A9541) has 54% of
/// its face box clipped and passes face-brightness (mean 198 of 255); his tack-sharp, well-lit face (_T1A0186) has 10%. Tentative: the
/// ends are set from those two (Tech Lead 2428: pass up to about 20%, fail from about 40%, linear between) and PROVISIONAL until the
/// labelled set and the shoots' distribution settle them (the todo says where).
pub const CLIP_GOOD: f64 = 0.20;
pub const CLIP_BAD: f64 = 0.40;

pub struct FaceBrightness;

impl Rubric for FaceBrightness {
    fn id(&self) -> &'static str {
        "face-brightness"
    }
    fn unit(&self) -> Unit {
        Unit::MeanBrightness
    }
    fn judge(&self, v: f64) -> Score {
        if v < DARK_GOOD {
            ramp(v, DARK_GOOD, DARK_BAD)
        } else {
            ramp(v.max(BRIGHT_GOOD), BRIGHT_GOOD, BRIGHT_BAD)
        }
    }
}

pub struct FaceClipped;

impl Rubric for FaceClipped {
    fn id(&self) -> &'static str {
        "face-clipped"
    }
    fn unit(&self) -> Unit {
        Unit::SubjectFraction
    }
    fn judge(&self, v: f64) -> Score {
        ramp(v.max(CLIP_GOOD), CLIP_GOOD, CLIP_BAD)
    }
}

pub struct FaceAgainstRest;

impl Rubric for FaceAgainstRest {
    fn id(&self) -> &'static str {
        "face-against-rest"
    }
    fn unit(&self) -> Unit {
        Unit::Stops
    }
    fn judge(&self, v: f64) -> Score {
        ramp(v.min(DARKER_GOOD), DARKER_GOOD, DARKER_BAD)
    }
}

pub struct FaceSides;

impl Rubric for FaceSides {
    fn id(&self) -> &'static str {
        "face-left-right"
    }
    fn unit(&self) -> Unit {
        Unit::Stops
    }
    fn judge(&self, v: f64) -> Score {
        ramp(v.abs().max(SIDE_GOOD), SIDE_GOOD, SIDE_BAD)
    }
}

pub struct FaceSpread;

impl Rubric for FaceSpread {
    fn id(&self) -> &'static str {
        "face-spread"
    }
    fn unit(&self) -> Unit {
        Unit::Stops
    }
    fn judge(&self, v: f64) -> Score {
        ramp(v.max(SPREAD_GOOD), SPREAD_GOOD, SPREAD_BAD)
    }
}

pub struct FaceSharpness;

impl Rubric for FaceSharpness {
    fn id(&self) -> &'static str {
        "face-sharpness"
    }
    fn unit(&self) -> Unit {
        Unit::LaplacianVariance
    }
    fn judge(&self, v: f64) -> Score {
        let (lo, hi) = (SHARP_BAD.ln(), SHARP_GOOD.ln());
        let t = ((v.max(1.0).ln() - lo) / (hi - lo)).clamp(0.0, 1.0);
        Score::new((4.0 * t) as f32)
    }
}

/// [`FaceSharpness`] stretched for ranking: see [`RANK_SHARP_TOP`].
pub struct FaceSharpnessRank;

impl Rubric for FaceSharpnessRank {
    fn id(&self) -> &'static str {
        "face-sharpness-rank"
    }
    fn unit(&self) -> Unit {
        Unit::LaplacianVariance
    }
    fn judge(&self, v: f64) -> Score {
        let (lo, hi) = (SHARP_BAD.ln(), RANK_SHARP_TOP.ln());
        let t = ((v.max(1.0).ln() - lo) / (hi - lo)).clamp(0.0, 1.0);
        Score::new((4.0 * t) as f32)
    }
}

/// Whether the eyes are open, from the more-closed eye's blink coefficient.
/// It reads lids, not gaze: a look down far enough to lower the lids reads
/// like closed eyes (the blendshapes' look-down values are as high on closed
/// eyes as on lowered ones, so they can't tell them apart), and so does a
/// squint. A face the mesh couldn't follow gets no reading ([`eyes_score`]).
pub struct EyesOpen;

impl Rubric for EyesOpen {
    fn id(&self) -> &'static str {
        "eyes-open"
    }
    fn unit(&self) -> Unit {
        Unit::BlinkCoefficient
    }
    fn judge(&self, v: f64) -> Score {
        ramp(v.max(BLINK_OPEN), BLINK_OPEN, BLINK_SHUT)
    }
}

/// The more-closed eye's blink coefficient, when the reading can be trusted
/// (Face Mesh at least [`MIN_MESH_FACE`] sure of the face).
pub fn blink_of(e: &Eyes) -> Option<f32> {
    (e.mesh_face >= MIN_MESH_FACE).then(|| e.blink[0].max(e.blink[1]))
}

/// Whether the eyes read as shut: the more-closed eye at [`BLINK_SHUT`] or more, on a mesh trusted to have followed the
/// face. The one rule for the word, the `eyes-closed` tag and the issue's blink (#788): a one-eye blink is shut for all
/// three. (The issue then asks the burst and the head's tilt whether it is a blink, a pose or a look down.)
pub fn eyes_shut(e: &Eyes) -> bool {
    blink_of(e).is_some_and(|b| b as f64 >= BLINK_SHUT)
}

/// The eyes' grade for a face, `None` without a trusted reading.
pub fn eyes_score(f: &Face) -> Option<Score> {
    f.eyes.as_ref().and_then(blink_of).and_then(|b| EyesOpen.score(Quantity::new(b as f64, Unit::BlinkCoefficient)))
}

/// Frames are one burst while each is at most this many seconds after the one
/// before it (capture times are whole seconds). Fitted on the eye trial's 52
/// labelled faces with their neighbours (docs/design/eye-state-trial.md,
/// "Burst and head tilt"): 2 s or more chained a held look into the frames
/// around it and lost blinks.
pub const BURST_GAP_S: i64 = 1;
/// Lowered lids on at least this many frames in a row of a burst, this one
/// included, are held: a pose (looking down, or eyes closed on purpose), not a
/// blink. A blink lasts a frame or two. In the trial every looking-down face
/// with burst neighbours sat in a run of 3 to 8; at 2 a pair of blink frames
/// counted as a pose, at 4 a held look of 3 counted as a blink.
pub const HELD_RUN: usize = 3;
/// With no burst neighbours to ask, lowered lids on a head pitched down at
/// least this many degrees (`Eyes::pitch`) read as looking down. The trial's
/// looking-down faces with no neighbours were pitched 9.7 to 15 degrees; the
/// closed eyes were pitched -18 to +1, but for one at 16 (a closed-eye frame
/// with the head bowed, which this calls looking down).
pub const HEAD_DOWN_DEG: f32 = 8.0;

/// What a frame's neighbours in its burst say about its lowered lids.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Burst {
    /// No neighbour within [`BURST_GAP_S`] with an eye reading on the same
    /// judged face, or the frame's place in a burst isn't known.
    #[default]
    Alone,
    /// The lids are lowered on fewer than [`HELD_RUN`] frames in a row, with
    /// open eyes beside them: a blink.
    Brief,
    /// The lids stay lowered for [`HELD_RUN`] frames or more: a pose.
    Held,
}

/// The call on a face's eyes, once the burst and head tilt are weighed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EyesCall {
    Open,
    /// Closed eyes or a blink: penalised with this grade.
    Closed(Score),
    /// Lowered lids held across the burst: a pose, not penalised.
    Held,
    /// Lowered lids on a frame with no burst neighbours and the head pitched
    /// down: looking down, not penalised.
    LookingDown,
}

impl EyesCall {
    /// The grade that counts against the frame, if any.
    pub fn penalty(self) -> Option<Score> {
        match self {
            EyesCall::Closed(s) => Some(s),
            _ => None,
        }
    }
}

/// Whether a face's lids read lowered (an [`EyesOpen`] grade under 4), `None`
/// without a trusted reading.
pub fn lids_lowered(f: &Face) -> Option<bool> {
    eyes_score(f).map(|s| s.get() < 4.0)
}

/// The call on `f`'s eyes in a frame whose place in its burst is `burst`.
/// `None` without a trusted reading.
pub fn eyes_call(f: &Face, burst: Burst) -> Option<EyesCall> {
    let score = eyes_score(f)?;
    if score.get() >= 4.0 {
        return Some(EyesCall::Open);
    }
    let head_down = f.eyes.as_ref().and_then(|e| e.pitch).is_some_and(|p| p >= HEAD_DOWN_DEG);
    Some(match burst {
        Burst::Held => EyesCall::Held,
        Burst::Brief => EyesCall::Closed(score),
        Burst::Alone if head_down => EyesCall::LookingDown,
        Burst::Alone => EyesCall::Closed(score),
    })
}

/// Where frame `i` sits in its burst. `frames` are a stack's frames in capture
/// order, each its capture time and whether its judged face's lids read
/// lowered (`None`: no trusted reading, passed over). From frame `i` outwards
/// each way, while each frame is within [`BURST_GAP_S`] of the one before, the
/// lowered lids are counted until the first open eyes.
pub fn burst_at(frames: &[(Option<i64>, Option<bool>)], i: usize) -> Burst {
    let Some(&(Some(t0), _)) = frames.get(i) else { return Burst::Alone };
    let (mut run, mut read) = (1usize, 0usize);
    for step in [-1isize, 1] {
        let (mut j, mut t) = (i as isize, t0);
        loop {
            j += step;
            let Some(&(tj, lowered)) = usize::try_from(j).ok().and_then(|j| frames.get(j)) else { break };
            match tj {
                Some(tj) if (tj - t).abs() <= BURST_GAP_S => t = tj,
                _ => break,
            }
            match lowered {
                None => continue,
                Some(true) => {
                    read += 1;
                    run += 1;
                }
                Some(false) => {
                    read += 1;
                    break;
                }
            }
        }
    }
    if read == 0 {
        Burst::Alone
    } else if run >= HELD_RUN {
        Burst::Held
    } else {
        Burst::Brief
    }
}

/// The face the frame is judged on: the largest with a confidence of at least
/// [`MIN_FACE_SCORE`], if it is at least [`MIN_FACE_HEIGHT`] of the frame's
/// short side.
pub fn judged(s: &Subjects) -> Option<&Face> {
    let min = min_height(s);
    s.faces.iter().find(|f| f.score >= MIN_FACE_SCORE).filter(|f| f.rect.height() >= min)
}

/// A face counts toward a group's blinks when it is at least this share of the
/// height of the tallest face that could be judged: the group, not the crowd or
/// the passers-by behind it (#174; a starting value, checked on the ceremony,
/// concert and dance frames: it dropped 167 of 3,592 faces, mostly the choir
/// and audience behind a group).
pub(crate) const COUNT_HEIGHT_SHARE: f32 = 0.5;
/// Up to this many faces one blink is the whole penalty; with more faces each
/// blink costs this many over the faces read (JW, 2026-09-12: "if there are four
/// faces, any blink is bad. As we grow from that, we have to subtract less per
/// blink because large crowds often have blinking.").
pub(crate) const FULL_PENALTY_FACES: f32 = 4.0;

/// The faces of a frame that count as its group: confident enough and tall
/// enough ([`MIN_FACE_SCORE`], [`MIN_FACE_HEIGHT`]) and at least
/// [`COUNT_HEIGHT_SHARE`] of the tallest such face.
pub(crate) fn counting(s: &Subjects) -> Vec<&Face> {
    let min = min_height(s);
    let ok: Vec<&Face> = s.faces.iter().filter(|f| f.score >= MIN_FACE_SCORE && f.rect.height() >= min).collect();
    let tallest = ok.iter().map(|f| f.rect.height()).fold(0.0f32, f32::max);
    ok.into_iter().filter(|f| f.rect.height() >= tallest * COUNT_HEIGHT_SHARE).collect()
}

/// What the eyes of a frame's group say (#174).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GroupEyes {
    /// The counting faces whose eyes could be read ([`eyes_call`] is not `None`):
    /// a face that could not be read is no evidence either way.
    pub read: usize,
    /// Of those, the ones with a penalty (a held pose or a look down is free).
    pub blinks: usize,
    /// `min(1, 4 * blinks / read)`: 0 without a blink, 1 from a quarter of the
    /// faces read (and always for up to four).
    pub weight: f32,
    /// The worst blink's grade.
    pub worst: Option<Score>,
    /// The most closed eye among the blinks, `eyeBlink` 0..1.
    pub worst_blink: Option<f32>,
}

impl GroupEyes {
    /// What the group's blinks cap the sharpness sub-score at (0..1, the eyes'
    /// grade's scale): `1 - weight * (1 - worst)`. With one face read this is
    /// that face's grade, as the rank had it. `None` without a blink.
    pub(crate) fn cap(&self) -> Option<f32> {
        self.worst.map(|w| 1.0 - self.weight * (1.0 - w.unit_interval()))
    }
}

/// The group's eyes in a frame whose place in its burst is `burst` (the burst
/// is the largest face's: every face is called by it).
pub(crate) fn group_eyes(s: &Subjects, burst: Burst) -> GroupEyes {
    let (mut read, mut blinks) = (0usize, 0usize);
    let (mut worst, mut worst_blink): (Option<Score>, Option<f32>) = (None, None);
    for f in counting(s) {
        let Some(call) = eyes_call(f, burst) else { continue };
        read += 1;
        if let Some(p) = call.penalty() {
            blinks += 1;
            worst = Some(worst.map_or(p, |w| if p < w { p } else { w }));
            let b = f.eyes.as_ref().and_then(blink_of).unwrap_or(0.0);
            worst_blink = Some(worst_blink.map_or(b, |w: f32| w.max(b)));
        }
    }
    let weight = if read == 0 { 0.0 } else { (FULL_PENALTY_FACES * blinks as f32 / read as f32).min(1.0) };
    GroupEyes { read, blinks, weight, worst, worst_blink }
}

/// One face's grades, each `None` when its value wasn't measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FaceScores {
    pub brightness: Option<Score>,
    /// A burnt-out face: any channel clipped over much of the box (#833). A light grade too.
    pub clipped: Option<Score>,
    pub against_rest: Option<Score>,
    /// The worse of left-right and spread.
    pub uneven: Option<Score>,
    pub sharp: Option<Score>,
}

impl FaceScores {
    /// The light grades only (brightness, clipped, against the rest, uneven): what may
    /// cap the rank's exposure sub-score.
    pub fn light_min(&self) -> Option<Score> {
        [self.brightness, self.clipped, self.against_rest, self.uneven].into_iter().flatten().reduce(|a, b| if b < a { b } else { a })
    }
}

fn worse(a: Option<Score>, b: Option<Score>) -> Option<Score> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b < a { b } else { a }),
        (a, None) => a,
        (None, b) => b,
    }
}

pub fn score_face(f: &Face) -> FaceScores {
    let q = |v: Option<f32>, u: Unit| v.map(|v| Quantity::new(v as f64, u));
    FaceScores {
        brightness: q(f.luma, Unit::MeanBrightness).and_then(|q| FaceBrightness.score(q)),
        clipped: q(f.clip_any, Unit::SubjectFraction).and_then(|q| FaceClipped.score(q)),
        against_rest: q(f.vs_rest_ev, Unit::Stops).and_then(|q| FaceAgainstRest.score(q)),
        uneven: worse(
            q(f.left_right_ev, Unit::Stops).and_then(|q| FaceSides.score(q)),
            q(f.spread_ev, Unit::Stops).and_then(|q| FaceSpread.score(q)),
        ),
        sharp: f.sharp.map(|v| Quantity::new(v, Unit::LaplacianVariance)).and_then(|q| FaceSharpness.score(q)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subjects::Rect;

    fn face() -> Face {
        Face {
            rect: Rect { x1: 0.4, y1: 0.2, x2: 0.5, y2: 0.35 },
            score: 0.9,
            landmarks: None,
            tiled: false,
            px: (800, 800),
            luma: Some(140.0),
            vs_rest_ev: Some(0.0),
            spread_ev: Some(2.0),
            left_right_ev: Some(0.2),
            top_bottom_ev: Some(0.0),
            clip_any: None,
            sharp: Some(200.0),
            eyes: None,
        }
    }

    fn eyes(blink: [f32; 2], mesh_face: f32) -> Option<Eyes> {
        Some(Eyes { mesh_face, blink, look_down: [0.0; 2], aspect: [0.3; 2], pitch: None, expression: None, look: None, eye_sharp: None })
    }

    #[test]
    fn open_eyes_score_four_and_closed_ones_zero_judged_on_the_more_closed_eye() {
        let mut f = face();
        assert_eq!(eyes_score(&f), None, "no reading, no grade");
        f.eyes = eyes([0.05, 0.48], 1.0);
        assert_eq!(eyes_score(&f), Some(Score::MAX));
        f.eyes = eyes([0.05, 0.8], 1.0);
        assert_eq!(eyes_score(&f), Some(Score::MIN), "one closed eye is a closed-eye frame");
        f.eyes = eyes([0.6, 0.6], 1.0);
        let mid = eyes_score(&f).unwrap().get();
        assert!(mid > 0.0 && mid < 4.0, "{mid}");
    }

    /// A blink is brief, a held look is a pose; frames too far apart, or with
    /// no reading, don't make a burst.
    #[test]
    fn a_burst_tells_a_blink_from_held_lids() {
        let (o, l, n) = (Some(false), Some(true), None);
        let at = |v: &[(i64, Option<bool>)], i| burst_at(&v.iter().map(|&(t, r)| (Some(t), r)).collect::<Vec<_>>(), i);
        let blink = [(0, o), (0, o), (1, l), (1, o), (2, o)];
        assert_eq!(at(&blink, 2), Burst::Brief);
        let two = [(0, o), (1, l), (1, l), (2, o)];
        assert_eq!(at(&two, 1), Burst::Brief, "two frames is still a blink");
        let held = [(0, o), (0, l), (1, l), (1, n), (2, l), (3, o)];
        assert_eq!(at(&held, 1), Burst::Held, "three lowered in a row, a frame without a reading passed over");
        assert_eq!(at(&held, 4), Burst::Held);
        let apart = [(0, l), (2, l), (4, l)];
        assert_eq!(at(&apart, 1), Burst::Alone, "frames 2 s apart are not one burst");
        let unread = [(0, n), (0, l), (1, n)];
        assert_eq!(at(&unread, 1), Burst::Alone, "neighbours without a reading say nothing");
        assert_eq!(burst_at(&[(None, l), (None, l), (None, l)], 1), Burst::Alone, "no capture time, no burst");
        // A chain: each frame within a second of the one before, though the
        // ends are further apart.
        let chain = [(0, l), (1, l), (2, l), (3, o)];
        assert_eq!(at(&chain, 0), Burst::Held);
    }

    /// The burst decides lowered lids; alone, the head's tilt does.
    #[test]
    fn lowered_lids_are_called_by_the_burst_then_the_head_tilt() {
        let mut f = face();
        f.eyes = Some(Eyes { mesh_face: 1.0, blink: [0.8, 0.8], look_down: [0.9; 2], aspect: [0.05; 2], pitch: Some(0.0), expression: None, look: None, eye_sharp: None });
        let closed = eyes_call(&f, Burst::Alone).unwrap();
        assert!(matches!(closed, EyesCall::Closed(s) if s == Score::MIN), "{closed:?}");
        assert_eq!(eyes_call(&f, Burst::Held), Some(EyesCall::Held));
        assert_eq!(eyes_call(&f, Burst::Held).unwrap().penalty(), None);
        assert!(eyes_call(&f, Burst::Brief).unwrap().penalty().is_some());
        f.eyes.as_mut().unwrap().pitch = Some(HEAD_DOWN_DEG + 2.0);
        assert_eq!(eyes_call(&f, Burst::Alone), Some(EyesCall::LookingDown), "alone, a bowed head with lowered lids looks down");
        assert!(eyes_call(&f, Burst::Brief).unwrap().penalty().is_some(), "a blink in a burst is a blink, head down or not");
        f.eyes.as_mut().unwrap().pitch = None;
        assert!(eyes_call(&f, Burst::Alone).unwrap().penalty().is_some(), "a record without the pitch keeps the per-frame rule");
        f.eyes = eyes([0.1, 0.1], 1.0);
        assert_eq!(eyes_call(&f, Burst::Brief), Some(EyesCall::Open));
        assert_eq!(lids_lowered(&f), Some(false));
    }

    #[test]
    fn a_reading_the_mesh_was_unsure_of_is_not_judged() {
        let mut f = face();
        f.eyes = eyes([0.98, 0.98], MIN_MESH_FACE - 0.01);
        assert_eq!(eyes_score(&f), None);
        assert_eq!(EyesOpen.score(Quantity::new(0.9, Unit::SubScore)), None, "a sub-score is not a blink coefficient");
    }

    #[test]
    fn the_rank_face_ramp_keeps_separating_faces_the_acceptability_ramp_calls_sharp() {
        let r = |v: f64| FaceSharpnessRank.judge(v).get();
        assert_eq!(FaceSharpness.judge(100.0), FaceSharpness.judge(400.0), "both 4 for acceptability");
        assert!(r(100.0) < r(400.0) && r(400.0) < 4.0);
        assert_eq!((r(SHARP_BAD), r(RANK_SHARP_TOP)), (0.0, 4.0));
    }

    #[test]
    fn a_well_lit_sharp_face_is_all_as() {
        let s = score_face(&face());
        assert_eq!((s.brightness, s.against_rest, s.uneven, s.sharp), (Some(Score::MAX), Some(Score::MAX), Some(Score::MAX), Some(Score::MAX)));
    }

    #[test]
    fn brightness_is_judged_on_both_sides_in_levels() {
        let c = |v: f64| FaceClipped.score(Quantity::new(v, Unit::SubjectFraction)).unwrap().get();
        assert_eq!((c(0.0), c(0.10), c(CLIP_GOOD), c(CLIP_BAD), c(0.54)), (4.0, 4.0, 4.0, 0.0, 0.0), "JW's tack face (10%) passes, his blown one (54%) fails");
        assert!((c(0.30) - 2.0).abs() < 1e-5, "{}", c(0.30));
        assert_eq!(FaceClipped.score(Quantity::new(0.5, Unit::Stops)), None, "stops are not a share");
        let b = |v: f64| FaceBrightness.score(Quantity::new(v, Unit::MeanBrightness)).unwrap().get();
        assert_eq!(b(DARK_BAD - 5.0), 0.0);
        assert_eq!(b(BRIGHT_BAD + 5.0), 0.0);
        assert!(b((DARK_GOOD + DARK_BAD) / 2.0) > 1.0 && b((DARK_GOOD + DARK_BAD) / 2.0) < 3.0);
        assert_eq!(b(128.0), 4.0);
        assert_eq!(FaceBrightness.score(Quantity::new(128.0, Unit::Stops)), None, "stops are not levels");
    }

    #[test]
    fn a_face_darker_than_the_background_scores_lower_and_a_brighter_one_does_not() {
        let r = |v: f64| FaceAgainstRest.judge(v).get();
        assert_eq!(r(1.5), 4.0, "a face brighter than the rest is not this rubric's problem");
        assert!(r(DARKER_GOOD) == 4.0 && r(-2.5) < 4.0 && r(DARKER_BAD) == 0.0);
    }

    #[test]
    fn uneven_light_is_the_worse_of_sides_and_spread_either_way_round() {
        let mut f = face();
        f.left_right_ev = Some(-2.0);
        let left = score_face(&f).uneven.unwrap();
        f.left_right_ev = Some(2.0);
        assert_eq!(score_face(&f).uneven.unwrap(), left, "which side is darker doesn't matter");
        assert!(left.get() < 4.0);
        f.left_right_ev = Some(0.0);
        f.spread_ev = Some(SPREAD_BAD as f32 + 1.0);
        assert_eq!(score_face(&f).uneven.unwrap().get(), 0.0);
    }

    /// #374: the bar is a share of the frame's short side, so the same face is judged in landscape and in portrait.
    #[test]
    fn the_same_face_is_judged_in_portrait_as_in_landscape() {
        // A 180 px tall face: 4.5% of a 4000 px high landscape frame, 3% of a 6000 px high portrait one.
        let at = |px: (u32, u32), height_share: f32| {
            let mut s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: px, persons: vec![], faces: vec![face()], tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 };
            s.faces[0].rect = Rect { x1: 0.4, y1: 0.2, x2: 0.45, y2: 0.2 + height_share };
            s
        };
        assert!(judged(&at((6000, 4000), 180.0 / 4000.0)).is_some(), "landscape, 180 px");
        assert!(judged(&at((4000, 6000), 180.0 / 6000.0)).is_some(), "portrait, the same 180 px");
        assert!(judged(&at((6000, 4000), 100.0 / 4000.0)).is_none() && judged(&at((4000, 6000), 100.0 / 6000.0)).is_none(), "100 px is too small in both");
        assert_eq!(min_height(&at((6000, 4000), 0.1)), MIN_FACE_HEIGHT, "a landscape frame keeps the calibrated number");
        assert_eq!(min_height(&at((0, 0), 0.1)), MIN_FACE_HEIGHT, "a record without a frame size keeps it too");
        // the group count uses the same bar
        let mut p = at((4000, 6000), 180.0 / 6000.0);
        p.faces.push(Face { rect: Rect { x1: 0.1, y1: 0.5, x2: 0.15, y2: 0.5 + 170.0 / 6000.0 }, ..face() });
        assert_eq!(counting(&p).len(), 2);
    }

    #[test]
    fn a_small_face_is_not_judged() {
        let mut s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (100, 100), persons: vec![], faces: vec![face()], tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 };
        assert!(judged(&s).is_some());
        s.faces[0].rect = Rect { x1: 0.4, y1: 0.2, x2: 0.41, y2: 0.2 + MIN_FACE_HEIGHT * 0.5 };
        assert!(judged(&s).is_none());
    }

    /// A big unsure "face" (YuNet on a hand) is passed over for the largest
    /// confident one.
    #[test]
    fn an_unsure_face_is_passed_over_for_a_confident_one() {
        let hand = Face { score: MIN_FACE_SCORE - 0.08, rect: Rect { x1: 0.1, y1: 0.1, x2: 0.5, y2: 0.6 }, ..face() };
        let s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (100, 100), persons: vec![], faces: vec![hand, face()], tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 };
        assert_eq!(judged(&s).unwrap().score, 0.9);
    }

    #[test]
    fn unmeasured_values_have_no_grade() {
        let f = Face { luma: None, vs_rest_ev: None, spread_ev: None, left_right_ev: None, sharp: None, ..face() };
        assert_eq!(score_face(&f), FaceScores::default());
    }
}

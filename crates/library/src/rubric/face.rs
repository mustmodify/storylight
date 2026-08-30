//! How well the main face is lit and how sharp it is, from the numbers
//! `crate::subjects` measures inside the face box.
//!
//! The face judged is the largest one, if it is big enough to judge
//! ([`judged`]); a smaller face (a crowd, a distant figure) is measured and
//! shown but not graded into the frame's issues. A frame with a person and no
//! face found gets no face grade at all.
//!
//! The ends are fitted to the numbers of the Witchy shoot and the Gertrude
//! Award Ceremony (docs/DECISIONS-TO-REVIEW.md, 2026-08-29 subjects): see each
//! constant.

use super::{Quantity, Rubric, Score, Unit};
use crate::subjects::{Face, Subjects};

/// Linear from 4 at `good` to 0 at `bad` (either direction), flat outside.
fn ramp(x: f64, good: f64, bad: f64) -> Score {
    let t = ((x - good) / (bad - good)).clamp(0.0, 1.0);
    Score::new((4.0 * (1.0 - t)) as f32)
}

/// The smallest face judged, as a share of the frame's height.
pub const MIN_FACE_HEIGHT: f32 = 0.04;

/// Face brightness (0..255): 4 between `DARK_GOOD` and `BRIGHT_GOOD`, 0 at
/// `DARK_BAD` and below or `BRIGHT_BAD` and above.
pub const DARK_GOOD: f64 = 70.0;
pub const DARK_BAD: f64 = 30.0;
pub const BRIGHT_GOOD: f64 = 215.0;
pub const BRIGHT_BAD: f64 = 245.0;

/// Face against the rest of the frame, stops: 4 down to `DARKER_GOOD` darker,
/// 0 at `DARKER_BAD` darker. A face brighter than the rest isn't judged here.
pub const DARKER_GOOD: f64 = -1.5;
pub const DARKER_BAD: f64 = -3.5;

/// Left against right half, stops either way: 4 up to `SIDE_GOOD`, 0 from
/// `SIDE_BAD`.
pub const SIDE_GOOD: f64 = 1.0;
pub const SIDE_BAD: f64 = 2.5;

/// Spread inside the face (90th over 10th percentile), stops.
pub const SPREAD_GOOD: f64 = 3.0;
pub const SPREAD_BAD: f64 = 5.5;

/// Face sharpness, variance of the Laplacian at the 1000 px grid's scale: 4 at
/// `SHARP_GOOD` and above, 0 at `SHARP_BAD` and below, on a log scale between.
pub const SHARP_GOOD: f64 = 60.0;
pub const SHARP_BAD: f64 = 8.0;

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

/// The face the frame is judged on: the largest, if it is at least
/// [`MIN_FACE_HEIGHT`] of the frame's height.
pub fn judged(s: &Subjects) -> Option<&Face> {
    s.faces.first().filter(|f| f.rect.height() >= MIN_FACE_HEIGHT)
}

/// One face's grades, each `None` when its value wasn't measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FaceScores {
    pub brightness: Option<Score>,
    pub against_rest: Option<Score>,
    /// The worse of left-right and spread.
    pub uneven: Option<Score>,
    pub sharp: Option<Score>,
}

impl FaceScores {
    /// The light grades only (brightness, against the rest, uneven): what may
    /// cap the rank's exposure sub-score.
    pub fn light_min(&self) -> Option<Score> {
        [self.brightness, self.against_rest, self.uneven].into_iter().flatten().reduce(|a, b| if b < a { b } else { a })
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
            sharp: Some(200.0),
        }
    }

    #[test]
    fn a_well_lit_sharp_face_is_all_as() {
        let s = score_face(&face());
        assert_eq!((s.brightness, s.against_rest, s.uneven, s.sharp), (Some(Score::MAX), Some(Score::MAX), Some(Score::MAX), Some(Score::MAX)));
    }

    #[test]
    fn brightness_is_judged_on_both_sides_in_levels() {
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

    #[test]
    fn a_small_face_is_not_judged() {
        let mut s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (100, 100), persons: vec![], faces: vec![face()], tiled: false };
        assert!(judged(&s).is_some());
        s.faces[0].rect = Rect { x1: 0.4, y1: 0.2, x2: 0.41, y2: 0.2 + MIN_FACE_HEIGHT * 0.5 };
        assert!(judged(&s).is_none());
    }

    #[test]
    fn unmeasured_values_have_no_grade() {
        let f = Face { luma: None, vs_rest_ev: None, spread_ev: None, left_right_ev: None, sharp: None, ..face() };
        assert_eq!(score_face(&f), FaceScores::default());
    }
}

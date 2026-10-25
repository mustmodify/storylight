//! A rating for a face (#788 F4), worked out on read from what the eye pass stored: are the eyes open, how sharp are
//! the eyes against the best of the same stack, and is the face smiling. 0 to 4, like every score here.
//!
//! It RANKS NOTHING. F5 (`examples/face_rating_probe`) tests whether the photo with the top rating is the one JW picked,
//! on his own shoots, before this feeds any rank; until it clearly beats chance on both shoots it is a number to look at.
//! Eye contact is not an input: its reading did not match what faces show (see `expression.rs`).

use crate::rubric::face::eyes_score;
use crate::subjects::Face;

/// What a face gives the rating, each `None` when it was not read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parts {
    /// The eyes' grade for open eyes (`eyes_score`), 0 (shut) to 1 (open).
    pub eyes_open: Option<f32>,
    /// The sharper eye's sharpness (`Eyes::eye_sharp`, variance of the Laplacian at 48 px across the eye).
    pub eye_sharp: Option<f64>,
    /// The two smile coefficients' mean, 0 to 1.
    pub smile: Option<f32>,
}

/// How much each part counts. A part a face lacks drops out and the rest are scaled to fill the 0 to 4.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weights {
    pub eyes_open: f32,
    pub eye_sharp: f32,
    pub smile: f32,
}

/// The weights used until F5 says otherwise: the eyes first, then how sharp they are against the stack, then the smile.
pub const DEFAULT_WEIGHTS: Weights = Weights { eyes_open: 0.4, eye_sharp: 0.4, smile: 0.2 };

/// The parts of one face.
pub fn parts_of(f: &Face) -> Parts {
    let e = f.eyes.as_ref();
    Parts {
        eyes_open: eyes_score(f).map(|s| s.get() / 4.0),
        eye_sharp: e.and_then(|e| e.eye_sharp).map(|s| s[0].max(s[1])),
        smile: e.and_then(|e| e.expression.as_ref()).map(|x| (x.smile[0] + x.smile[1]) / 2.0),
    }
}

/// The face's rating, 0 to 4, or `None` when no part was read. `best_eye_sharp` is the best eye sharpness among the
/// stack's frames for this face (the stack is the reference, not an absolute: noise raises the raw number); without
/// it, or with 0, the sharpness part is left out.
pub fn rating(p: &Parts, best_eye_sharp: Option<f64>, w: &Weights) -> Option<f32> {
    let sharp_rel = match (p.eye_sharp, best_eye_sharp) {
        (Some(s), Some(b)) if b > 0.0 => Some(((s / b) as f32).clamp(0.0, 1.0)),
        _ => None,
    };
    let parts = [(p.eyes_open, w.eyes_open), (sharp_rel, w.eye_sharp), (p.smile.map(|s| s.clamp(0.0, 1.0)), w.smile)];
    let (sum, wsum) = parts.iter().filter_map(|(v, w)| v.map(|v| (v * w, *w))).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    (wsum > 0.0).then(|| 4.0 * sum / wsum)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(eyes: Option<f32>, sharp: Option<f64>, smile: Option<f32>) -> Parts {
        Parts { eyes_open: eyes, eye_sharp: sharp, smile }
    }

    #[test]
    fn a_sharper_eye_a_wider_open_eye_and_a_smile_each_rate_higher() {
        let w = DEFAULT_WEIGHTS;
        let base = rating(&parts(Some(1.0), Some(20.0), Some(0.0)), Some(40.0), &w).unwrap();
        assert!(rating(&parts(Some(1.0), Some(40.0), Some(0.0)), Some(40.0), &w).unwrap() > base, "sharper eyes");
        assert!(rating(&parts(Some(0.0), Some(20.0), Some(0.0)), Some(40.0), &w).unwrap() < base, "shut eyes");
        assert!(rating(&parts(Some(1.0), Some(20.0), Some(0.9)), Some(40.0), &w).unwrap() > base, "a smile");
    }

    #[test]
    fn the_best_of_the_stack_with_open_eyes_and_a_smile_rates_four() {
        assert_eq!(rating(&parts(Some(1.0), Some(40.0), Some(1.0)), Some(40.0), &DEFAULT_WEIGHTS), Some(4.0));
        // Sharper than the stack's "best" (a stale reference) clamps to the best rather than passing 4.
        assert_eq!(rating(&parts(Some(1.0), Some(80.0), Some(1.0)), Some(40.0), &DEFAULT_WEIGHTS), Some(4.0));
    }

    #[test]
    fn a_missing_part_drops_out_and_the_rest_fill_the_scale() {
        // Smile unread: eyes open and best-sharp still make a 4.
        assert_eq!(rating(&parts(Some(1.0), Some(40.0), None), Some(40.0), &DEFAULT_WEIGHTS), Some(4.0));
        // No stack reference: the sharpness part is out.
        assert_eq!(rating(&parts(Some(1.0), Some(40.0), Some(1.0)), None, &DEFAULT_WEIGHTS), Some(4.0));
        assert_eq!(rating(&parts(Some(0.5), None, None), None, &DEFAULT_WEIGHTS), Some(2.0));
        // Nothing read: no rating.
        assert_eq!(rating(&parts(None, None, None), Some(40.0), &DEFAULT_WEIGHTS), None);
    }

    #[test]
    fn a_zero_weight_part_does_not_count() {
        let eyes_only = Weights { eyes_open: 1.0, eye_sharp: 0.0, smile: 0.0 };
        assert_eq!(rating(&parts(Some(0.25), Some(40.0), Some(1.0)), Some(40.0), &eyes_only), Some(1.0));
    }
}

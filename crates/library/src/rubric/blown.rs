//! How bad a frame's blown area is, from the numbers `crate::blown` measures.
//!
//! Two rubrics, both on a share of the frame: the largest connected blown
//! region (one big patch is what the eye sees as blown), and the total blown
//! share. Each is 4 at or under its `good` end and 0 at or over its `bad` end,
//! falling on a log scale between: a patch twice as big is about as much worse
//! at 0.2% of the frame as at 2%.
//!
//! The ends were picked from the numbers of all 1797 frames of the 2026-08-29
//! Witchy shoot (a forest shoot, where nearly every frame has sky showing
//! through trees): the median frame has 0.11% of its area in its largest blown
//! patch and 0.65% blown in total, the 95th percentile 0.46% and 2.1%. The good
//! ends sit above what ordinary sky gaps give (largest 0.25%, total 2%) so a
//! frame with only sparkle stays an A; the bad ends are where a patch is plainly
//! a blown subject (2.5% of the frame in one piece, 10% in total). See
//! docs/old/decisions-2026-10.md, 2026-08-29. First-pass, not fitted to labels.

use super::{Quantity, Rubric, Score, Unit};
use crate::blown::BlownArea;

/// A share of the frame: 4 at or under `good`, 0 at or over `bad`, log-linear
/// between.
fn falling(x: f64, good: f64, bad: f64) -> Score {
    let x = x.max(good);
    let t = ((x / good).ln() / (bad / good).ln()).clamp(0.0, 1.0);
    Score::new((4.0 * (1.0 - t)) as f32)
}

/// The largest connected blown region.
pub const LARGEST_GOOD: f64 = 0.0025;
pub const LARGEST_BAD: f64 = 0.025;
/// The total blown share.
pub const SHARE_GOOD: f64 = 0.02;
pub const SHARE_BAD: f64 = 0.10;

pub struct LargestBlownRegion;

impl Rubric for LargestBlownRegion {
    fn id(&self) -> &'static str {
        "blown-largest-region"
    }
    fn unit(&self) -> Unit {
        Unit::FrameFraction
    }
    fn judge(&self, v: f64) -> Score {
        falling(v, LARGEST_GOOD, LARGEST_BAD)
    }
}

pub struct BlownShare;

impl Rubric for BlownShare {
    fn id(&self) -> &'static str {
        "blown-share"
    }
    fn unit(&self) -> Unit {
        Unit::FrameFraction
    }
    fn judge(&self, v: f64) -> Score {
        falling(v, SHARE_GOOD, SHARE_BAD)
    }
}

/// The frame's blown-area score: the worse of the two rubrics (the weakest
/// link, as everywhere else).
pub fn score_area(a: &BlownArea) -> Score {
    let big = LargestBlownRegion.score(Quantity::fraction(a.largest_blown)).unwrap_or(Score::MAX);
    let all = BlownShare.score(Quantity::fraction(a.blown)).unwrap_or(Score::MAX);
    if big < all { big } else { all }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(blown: f32, largest: f32) -> BlownArea {
        BlownArea { blown, near_white: blown, largest_blown: largest, largest_near_white: largest }
    }

    #[test]
    fn nothing_blown_is_an_a_and_a_lot_is_an_f() {
        assert_eq!(score_area(&area(0.0, 0.0)).get(), 4.0);
        assert_eq!(score_area(&area(0.5, 0.5)).get(), 0.0);
    }

    #[test]
    fn a_bigger_patch_scores_lower() {
        let s = |l: f32| LargestBlownRegion.score(Quantity::fraction(l)).unwrap().get();
        assert!(s(0.002) > s(0.01) && s(0.01) > s(0.03));
    }

    #[test]
    fn the_worse_of_the_two_counts() {
        // One patch with little total, and lots of sparkle with no big patch.
        let patch = score_area(&area(0.02, 0.02));
        let sparkle = score_area(&area(0.06, 0.0005));
        assert!(patch.get() < 4.0 && sparkle.get() < 4.0);
        assert!((sparkle.get() - BlownShare.judge(0.06).get()).abs() < 1e-4, "the share rubric is the weaker one here");
    }

    #[test]
    fn the_wrong_unit_is_refused() {
        assert_eq!(LargestBlownRegion.score(Quantity::new(0.01, Unit::SubScore)), None);
    }
}

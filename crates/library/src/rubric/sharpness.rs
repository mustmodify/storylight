//! The sharpness grade: the sharpest region's Laplacian variance on the 1000 px
//! preview, in whole-step buckets fitted to JW's hand-labelled frames
//! (7569/7570 = 0, 7670/7671 = 2, 7673/7674 = 4) rather than to a collection's
//! distribution, so "useless" means genuinely soft, not merely worst-in-batch.
//! Absolute variance rises with sensor noise, so high-ISO frames can read too
//! sharp; recalibrate with more labels.

use super::{Rubric, Score, Unit};

pub struct SharpnessBuckets;

impl Rubric for SharpnessBuckets {
    fn id(&self) -> &'static str {
        "sharpness"
    }
    fn unit(&self) -> Unit {
        Unit::LaplacianVariance
    }
    fn judge(&self, best_region: f64) -> Score {
        Score::new(if best_region >= 700.0 {
            4.0
        } else if best_region >= 420.0 {
            3.0
        } else if best_region >= 250.0 {
            2.0
        } else if best_region >= 140.0 {
            1.0
        } else {
            0.0
        })
    }
}

/// The rank's continuous sharpness sub-score: a smooth log ramp over the same
/// best-region variance the buckets grade, so two "sharp enough" frames still
/// separate. 0 at a variance of 90 or less, 4 at 800 or more; a variance under 1
/// counts as 1. (The badge keeps the calibrated buckets.)
pub struct SharpnessRamp;

const RAMP_LOW: f64 = 90.0;
const RAMP_HIGH: f64 = 800.0;

impl Rubric for SharpnessRamp {
    fn id(&self) -> &'static str {
        "sharpness-ramp"
    }
    fn unit(&self) -> Unit {
        Unit::LaplacianVariance
    }
    fn judge(&self, best_region: f64) -> Score {
        let (lo, hi) = (RAMP_LOW.ln(), RAMP_HIGH.ln());
        let t = ((best_region.max(1.0).ln() - lo) / (hi - lo)).clamp(0.0, 1.0);
        Score::new((t * 4.0) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The function this replaced, copied here so the rubric is proven
    /// identical to it.
    fn old_sharpness_score(best_region: f64) -> f32 {
        if best_region >= 700.0 {
            4.0
        } else if best_region >= 420.0 {
            3.0
        } else if best_region >= 250.0 {
            2.0
        } else if best_region >= 140.0 {
            1.0
        } else {
            0.0
        }
    }

    #[test]
    fn identical_to_the_old_sharpness_score_everywhere() {
        let mut v = -5.0;
        while v < 3000.0 {
            assert_eq!(SharpnessBuckets.judge(v).get(), old_sharpness_score(v), "at {v}");
            v += 0.25;
        }
        for edge in [139.999, 140.0, 249.999, 250.0, 419.999, 420.0, 699.999, 700.0] {
            assert_eq!(SharpnessBuckets.judge(edge).get(), old_sharpness_score(edge), "at {edge}");
        }
    }
}

#[cfg(test)]
mod ramp_tests {
    use super::*;

    /// The function this replaced (`sharp_subscore` in lib.rs), copied here so
    /// the rubric is proven identical to it.
    fn old_sharp_subscore(best_region: f64) -> f32 {
        let lo = 90.0_f64.ln();
        let hi = 800.0_f64.ln();
        (((best_region.max(1.0).ln() - lo) / (hi - lo)).clamp(0.0, 1.0)) as f32
    }

    fn new_sub(v: f64) -> f32 {
        SharpnessRamp.judge(v).unit_interval()
    }

    #[test]
    fn identical_to_the_old_sharp_subscore_everywhere() {
        let mut n = 0u32;
        let mut v = -5.0;
        while v < 3000.0 {
            assert_eq!(new_sub(v).to_bits(), old_sharp_subscore(v).to_bits(), "at {v}");
            v += 0.125;
            n += 1;
        }
        let edges = [
            0.0, 0.999, 1.0, 1.001, 89.999, 90.0, 90.001, 799.999, 800.0, 800.001, 1e6, f64::MAX, f64::INFINITY, f64::NEG_INFINITY, f64::NAN,
        ];
        for e in edges {
            assert_eq!(new_sub(e).to_bits(), old_sharp_subscore(e).to_bits(), "at {e}");
            n += 1;
        }
        eprintln!("sharpness ramp: {n} inputs identical");
    }

    #[test]
    fn the_ramp_is_monotone_and_bounded() {
        let (a, b, c) = (new_sub(50.0), new_sub(300.0), new_sub(900.0));
        assert!(a < b && b < c);
        assert_eq!((new_sub(1.0), new_sub(5000.0)), (0.0, 1.0));
    }
}

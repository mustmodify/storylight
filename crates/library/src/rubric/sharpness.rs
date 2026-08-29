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

//! How bad the blown area on the main person is, from the numbers
//! `crate::subjects` measures inside the person's box.
//!
//! The whole-frame blown rubrics (`rubric::blown`) judge a share of the frame,
//! so sun on a white dress that fills a fifth of a person but under 1% of the
//! frame scores an A there. These judge the same measure as a share of the
//! person's box. The person judged is the most confident one ([`judged`]).
//!
//! Each is 4 at or under its `good` end and 0 at or over its `bad` end, on a log
//! scale between, like the frame's. The ends are fitted to the Witchy shoot's
//! numbers (docs/old/decisions-2026-10.md, 2026-08-29 subjects): see the
//! constants.

use super::{Rubric, Score, Unit};
use crate::subjects::{Person, Subjects};

fn falling(x: f64, good: f64, bad: f64) -> Score {
    let x = x.max(good);
    let t = ((x / good).ln() / (bad / good).ln()).clamp(0.0, 1.0);
    Score::new((4.0 * (1.0 - t)) as f32)
}

/// The largest connected blown region inside the person's box, as a share of
/// the box. Over the 1797 Witchy frames the most confident person's 95th
/// percentile is 0.9% and the 99th 1.8%; a white dress in full sun measured
/// 2.6% to 3.1% (`_T1A9210`, `_T1A9214`, `_T1A9622`), which this makes a C or D.
pub const LARGEST_GOOD: f64 = 0.01;
pub const LARGEST_BAD: f64 = 0.06;
/// All blown pixels inside the box, as a share of the box (Witchy 95th
/// percentile 3.0%; the sunlit dresses 5% to 9%).
pub const SHARE_GOOD: f64 = 0.03;
pub const SHARE_BAD: f64 = 0.15;

pub struct SubjectLargestBlown;

impl Rubric for SubjectLargestBlown {
    fn id(&self) -> &'static str {
        "subject-blown-largest-region"
    }
    fn unit(&self) -> Unit {
        Unit::SubjectFraction
    }
    fn judge(&self, v: f64) -> Score {
        falling(v, LARGEST_GOOD, LARGEST_BAD)
    }
}

pub struct SubjectBlownShare;

impl Rubric for SubjectBlownShare {
    fn id(&self) -> &'static str {
        "subject-blown-share"
    }
    fn unit(&self) -> Unit {
        Unit::SubjectFraction
    }
    fn judge(&self, v: f64) -> Score {
        falling(v, SHARE_GOOD, SHARE_BAD)
    }
}

/// The person the frame is judged on: the most confident one (the record lists
/// them most confident first).
pub fn judged(s: &Subjects) -> Option<&Person> {
    s.persons.first()
}

/// The person's blown score: the worse of the two rubrics, or `None` when the
/// box couldn't be measured.
pub fn score_person(p: &Person) -> Option<Score> {
    use super::Quantity;
    let b = p.blown?;
    let q = |v: f32| Quantity::new(v as f64, Unit::SubjectFraction);
    let big = SubjectLargestBlown.score(q(b.largest_blown)).unwrap_or(Score::MAX);
    let all = SubjectBlownShare.score(q(b.blown)).unwrap_or(Score::MAX);
    Some(if big < all { big } else { all })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blown::BlownArea;
    use crate::rubric::Quantity;
    use crate::subjects::Rect;

    fn person(blown: f32, largest: f32) -> Person {
        Person {
            rect: Rect { x1: 0.2, y1: 0.1, x2: 0.5, y2: 0.9 },
            score: 0.9,
            blown: Some(BlownArea { blown, near_white: blown, largest_blown: largest, largest_near_white: largest }),
        }
    }

    #[test]
    fn nothing_blown_on_the_person_is_an_a_and_a_blown_dress_is_an_f() {
        assert_eq!(score_person(&person(0.0, 0.0)).unwrap().get(), 4.0);
        assert_eq!(score_person(&person(0.4, 0.3)).unwrap().get(), 0.0);
    }

    #[test]
    fn a_bigger_share_of_the_person_scores_lower() {
        let s = |v: f64| SubjectLargestBlown.judge(v).get();
        assert!(s(LARGEST_GOOD) == 4.0 && s(0.03) > s(0.06) && s(LARGEST_BAD) == 0.0);
    }

    #[test]
    fn the_worse_of_the_two_counts() {
        // Sparkle all over the person with no big patch: the share decides.
        let sparkle = score_person(&person(0.08, 0.005)).unwrap();
        assert!((sparkle.get() - SubjectBlownShare.judge(0.08).get()).abs() < 1e-4 && sparkle.get() < 4.0, "{sparkle:?}");
    }

    #[test]
    fn a_share_of_the_frame_is_refused() {
        assert_eq!(SubjectLargestBlown.score(Quantity::fraction(0.05)), None, "a frame fraction is not a subject fraction");
        assert!(SubjectLargestBlown.score(Quantity::new(0.05, Unit::SubjectFraction)).is_some());
    }

    #[test]
    fn an_unmeasured_box_is_not_scored() {
        assert_eq!(score_person(&Person { blown: None, ..person(0.0, 0.0) }), None);
    }
}

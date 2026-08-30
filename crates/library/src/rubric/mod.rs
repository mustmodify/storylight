//! Rubrics: a value goes in, a score comes out.
//!
//! A rubric holds the judgement and nothing else. Measurement code (`analysis`, `tone`,
//! `blown`, `sharpness_of`) produces numbers and contains no scoring; a rubric
//! contains no measurement. The presenter's graded rows, `frame_issues` and the
//! rank's exposure, contrast, colour and sharpness sub-scores get their scores from here.
//!
//! # Scores
//!
//! A [`Score`] is 0.0 to 4.0, the one report-card scale of the whole app (the
//! README, the health metrics, the MCP tools): 4 is an A, 3 a B, 2 a C, 1 a D,
//! and below 0.7 an F. The letter bands are [`Score::letter`]: A from 3.5, B from
//! 2.5, C from 1.5, D from 0.7. 3.0 (a B) is healthy.
//!
//! # Units
//!
//! A value reaches a rubric as a [`Quantity`], the number with its [`Unit`].
//! Each rubric declares the unit it expects ([`Rubric::unit`]). A quantity in
//! another unit gets `None`: it is never converted, because a conversion is a
//! second piece of judgement hiding in the call.
//!
//! Weights (how much one rubric counts against another) are not here.

pub mod blown;
pub mod face;
pub mod sharpness;
pub mod subject;
pub mod tone;

use serde::Serialize;

/// 0.0 (worst) to 4.0 (best). Out-of-range input is clamped and NaN is 0, so a
/// `Score` is always on the scale.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Serialize)]
pub struct Score(f32);

impl Score {
    pub const MIN: Score = Score(0.0);
    pub const MAX: Score = Score(4.0);

    pub fn new(v: f32) -> Score {
        Score(if v.is_nan() { 0.0 } else { v.clamp(0.0, 4.0) })
    }

    pub fn get(self) -> f32 {
        self.0
    }

    /// The score as a 0..1 value (the score over four, exact): the form the rank
    /// and the analysis record keep their sub-scores in.
    pub fn unit_interval(self) -> f32 {
        self.0 / 4.0
    }

    /// The report-card letter: A from 3.5, B from 2.5, C from 1.5, D from 0.7,
    /// else F.
    pub fn letter(self) -> char {
        match self.0 {
            s if s >= 3.5 => 'A',
            s if s >= 2.5 => 'B',
            s if s >= 1.5 => 'C',
            s if s >= 0.7 => 'D',
            _ => 'F',
        }
    }
}

/// What a number counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// A share of the frame, 0..1.
    FrameFraction,
    /// A share of a detected subject's box (a person), 0..1: not the frame.
    SubjectFraction,
    /// A difference in light, in stops: log2 of a ratio of linear brightness.
    Stops,
    /// Variance of the Laplacian of the 1000 px preview: the sharpness measure.
    LaplacianVariance,
    /// A 0..1 sub-score from the rank (exposure, contrast, colour, sharpness).
    SubScore,
    /// Mean brightness of the frame, 0..255 (8-bit levels).
    MeanBrightness,
    /// Brightness spread (95th percentile minus 5th) in 8-bit levels, 0..255.
    BrightnessSpread,
    /// Hasler-Susstrunk colourfulness index, about 0 (grey) to 100+ (vivid).
    Colourfulness,
    /// A value already on the 0..4 scale (a stored score being shown).
    Score,
    /// A face blendshape coefficient (MediaPipe's `eyeBlink`), 0 (eye open) to
    /// 1 (eye closed).
    BlinkCoefficient,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quantity {
    pub value: f64,
    pub unit: Unit,
}

impl Quantity {
    pub fn new(value: f64, unit: Unit) -> Quantity {
        Quantity { value, unit }
    }
    pub fn fraction(v: f32) -> Quantity {
        Quantity::new(v as f64, Unit::FrameFraction)
    }
}

pub trait Rubric {
    /// Stable name, for logs and tests.
    fn id(&self) -> &'static str;
    /// The only unit this rubric scores.
    fn unit(&self) -> Unit;
    /// The score for `q`, or `None` when `q` is in another unit or isn't a
    /// finite number.
    fn score(&self, q: Quantity) -> Option<Score> {
        (q.unit == self.unit() && q.value.is_finite()).then(|| self.judge(q.value))
    }
    /// The judgement itself, on a value already known to be in
    /// [`Rubric::unit`].
    fn judge(&self, value: f64) -> Score;
}

/// A 0..1 sub-score shown on the 0..4 scale: the value times four.
pub struct SubScoreRubric;

impl Rubric for SubScoreRubric {
    fn id(&self) -> &'static str {
        "sub-score"
    }
    fn unit(&self) -> Unit {
        Unit::SubScore
    }
    fn judge(&self, v: f64) -> Score {
        Score::new((v * 4.0) as f32)
    }
}

/// A value that is already a score: shown as it is.
pub struct AlreadyScored;

impl Rubric for AlreadyScored {
    fn id(&self) -> &'static str {
        "already-scored"
    }
    fn unit(&self) -> Unit {
        Unit::Score
    }
    fn judge(&self, v: f64) -> Score {
        Score::new(v as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_stay_on_the_scale() {
        assert_eq!(Score::new(9.0).get(), 4.0);
        assert_eq!(Score::new(-1.0).get(), 0.0);
        assert_eq!(Score::new(f32::NAN).get(), 0.0);
    }

    #[test]
    fn letters_are_the_report_card_bands() {
        let l = |v| Score::new(v).letter();
        assert_eq!((l(4.0), l(3.5), l(3.49), l(2.5), l(1.5), l(0.7), l(0.69), l(0.0)), ('A', 'A', 'B', 'B', 'C', 'D', 'F', 'F'));
    }

    #[test]
    fn a_quantity_in_another_unit_is_refused_not_converted() {
        assert_eq!(SubScoreRubric.score(Quantity::new(0.5, Unit::SubScore)), Some(Score::new(2.0)));
        assert_eq!(SubScoreRubric.score(Quantity::new(0.5, Unit::FrameFraction)), None);
        assert_eq!(SubScoreRubric.score(Quantity::new(f64::NAN, Unit::SubScore)), None);
    }
}

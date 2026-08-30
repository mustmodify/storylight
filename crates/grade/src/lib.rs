//! The report-card letter of a score on Storylight's 0 (worst) to 4 (best)
//! scale, the one definition every part of the app reads letters off: the
//! photo rubrics (`storylight_library::rubric::Score::letter`), the MCP tools
//! that print them, and the system-health metrics
//! (`storylight_metrics::Score::grade` and its colour bands).
//!
//! | score       | letter |
//! |-------------|--------|
//! | 3.5 or more | A      |
//! | 2.5 to 3.5  | B      |
//! | 1.5 to 2.5  | C      |
//! | 0.7 to 1.5  | D      |
//! | below 0.7   | F      |
//!
//! Each band's lower edge belongs to it (2.5 is a B). Below 0.7 is a failure,
//! so the F band is wider than the half-point rounding the others follow. NaN
//! is an F.

/// The lowest score of each letter, best first.
pub const BANDS: [(char, f32); 4] = [('A', 3.5), ('B', 2.5), ('C', 1.5), ('D', 0.7)];

/// The letter `points` reads as (see the crate docs for the bands).
pub fn letter(points: f32) -> char {
    BANDS.iter().find(|(_, low)| points >= *low).map_or('F', |(l, _)| *l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_the_report_card_bands() {
        let cases = [(4.0, 'A'), (3.5, 'A'), (3.49, 'B'), (2.5, 'B'), (2.49, 'C'), (1.5, 'C'), (1.49, 'D'), (0.7, 'D'), (0.69, 'F'), (0.5, 'F'), (0.0, 'F'), (-1.0, 'F'), (9.0, 'A')];
        for (p, l) in cases {
            assert_eq!(letter(p), l, "at {p}");
        }
        assert_eq!(letter(f32::NAN), 'F');
    }
}

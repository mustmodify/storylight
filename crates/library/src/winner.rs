//! Who wins a stack, and who is its cover (#710): one rule for everything that picks one.
//!
//! The best-of-stack winner (the trophy) is the highest-ranked frame that was measured and is not rejected. When every
//! measured frame is rejected there is no winner, but the stack still has a cover: its highest-ranked frame, rejects
//! included, so a stack card never shows nothing. A frame that could not be measured is last and is neither. The
//! drawer's order, its trophy, the stack card's cover, the cover under a flag filter and the MCP ranking all follow this;
//! `ui/stack-quality.js` `rankFrames` is the same rule for the screen.

/// One frame of a stack, as the rule sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contender {
    /// Its rank score (a hand score replaces the measured one), `None` for a frame that could not be measured.
    pub rank: Option<f32>,
    pub rejected: bool,
    /// An Adobe DNG file: never an automatic cover while the stack has any other frame (#792).
    pub dng: bool,
}

/// What the rule decides: the frames' indices best first, the winner and the cover.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub order: Vec<usize>,
    pub winner: Option<usize>,
    pub cover: Option<usize>,
}

/// Order `frames` best-first (rank descending, capture order breaking a tie, unmeasured last) and pick the winner and
/// the cover.
pub fn decide(frames: &[Contender]) -> Outcome {
    let mut order: Vec<usize> = (0..frames.len()).collect();
    order.sort_by(|&a, &b| {
        let (ra, rb) = (frames[a].rank, frames[b].rank);
        match (ra, rb) {
            (Some(x), Some(y)) => y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
        .then(a.cmp(&b))
    });
    let measured = |i: &usize| frames[*i].rank.is_some();
    let winner = order.iter().copied().find(|i| measured(i) && !frames[*i].rejected);
    // The cover is the winner, or the best reject; but never a DNG while another kind of frame is in the stack (#792). With
    // such a frame in the stack and none of those measured, there is no cover here: the caller's own pick is made from the
    // non-DNG frames.
    let has_other = frames.iter().any(|f| !f.dng);
    let cover = if has_other {
        let ok = |i: &usize| measured(i) && !frames[*i].dng;
        order.iter().copied().find(|i| ok(i) && !frames[*i].rejected).or_else(|| order.iter().copied().find(ok))
    } else {
        winner.or_else(|| order.iter().copied().find(measured))
    };
    Outcome { order, winner, cover }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(rank: Option<f32>, rejected: bool) -> Contender {
        Contender { rank, rejected, dng: false }
    }
    fn dng(rank: Option<f32>, rejected: bool) -> Contender {
        Contender { rank, rejected, dng: true }
    }

    /// #792: a DNG is never the automatic cover while the stack has another kind of frame; the cover is the best of those.
    #[test]
    fn a_dng_is_not_the_cover_while_another_frame_can_be() {
        let o = decide(&[dng(Some(3.9), false), c(Some(2.0), false), c(Some(1.0), false)]);
        assert_eq!(o.winner, Some(0), "the trophy still goes to the best frame");
        assert_eq!(o.cover, Some(1), "but the cover is the best frame that is not a DNG");
        // only a reject is not a DNG: it still beats a DNG as the cover
        let o = decide(&[dng(Some(3.9), false), c(Some(2.0), true)]);
        assert_eq!(o.cover, Some(1));
        // the other frames not measured yet: no cover from here, never the DNG
        let o = decide(&[dng(Some(3.9), false), c(None, false)]);
        assert_eq!(o.cover, None);
    }

    /// #792: a stack of DNGs only has a DNG cover, as before.
    #[test]
    fn a_stack_of_only_dngs_covers_with_a_dng() {
        let o = decide(&[dng(Some(2.0), false), dng(Some(3.0), false)]);
        assert_eq!((o.winner, o.cover), (Some(1), Some(1)));
        let o = decide(&[dng(Some(2.0), true), dng(Some(3.0), true)]);
        assert_eq!((o.winner, o.cover), (None, Some(1)));
    }

    #[test]
    fn the_best_measured_frame_wins_and_covers() {
        let o = decide(&[c(Some(2.0), false), c(Some(3.5), false), c(Some(1.0), false)]);
        assert_eq!((o.order, o.winner, o.cover), (vec![1, 0, 2], Some(1), Some(1)));
    }

    /// A rejected frame never wins: the winner and the cover are the next unrejected frame.
    #[test]
    fn a_rejected_top_frame_is_passed_over() {
        let o = decide(&[c(Some(2.0), false), c(Some(3.5), true), c(Some(1.0), false)]);
        assert_eq!(o.order, vec![1, 0, 2], "it still sorts by rank");
        assert_eq!((o.winner, o.cover), (Some(0), Some(0)));
    }

    /// Every frame rejected: no trophy, but the cover is the top-ranked reject, never nothing.
    #[test]
    fn a_stack_of_rejects_has_no_winner_but_still_a_cover() {
        let o = decide(&[c(Some(2.0), true), c(Some(3.5), true)]);
        assert_eq!((o.winner, o.cover), (None, Some(1)));
    }

    /// An unmeasured frame is last and neither winner nor cover while anything else was measured; ties keep capture order.
    #[test]
    fn an_unmeasured_frame_is_last_and_ties_keep_capture_order() {
        let o = decide(&[c(None, false), c(Some(2.0), false), c(Some(2.0), false)]);
        assert_eq!((o.order, o.winner, o.cover), (vec![1, 2, 0], Some(1), Some(1)));
        let none = decide(&[c(None, false), c(None, true)]);
        assert_eq!((none.winner, none.cover), (None, None), "nothing measured: no winner, no cover");
        let rej_and_unmeasured = decide(&[c(None, false), c(Some(1.0), true)]);
        assert_eq!((rej_and_unmeasured.winner, rej_and_unmeasured.cover), (None, Some(1)));
    }

    /// A hand score is just a rank: 4 on a low frame gives it the trophy.
    #[test]
    fn a_hand_score_that_tops_the_rest_wins() {
        let o = decide(&[c(Some(3.0), false), c(Some(4.0), false)]);
        assert_eq!(o.winner, Some(1));
    }
}

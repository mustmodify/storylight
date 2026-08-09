//! The guard that decides whether an mtime is repairable.
//!
//! Getting this wrong is not a cosmetic bug: classifying a clock offset as a
//! copy rewrites the mtime of a file that was correct. The numbers below are
//! from the real library on 2026-08-09 — Safari's 1547 hour-shifted frames
//! and Sunset April 24's 16 copied ones.

use storylight_ingest::capture::{
    classify_drift, Drift, AGREE_SECS as TOL, NEAR_HOUR_SECS as NEAR_HOUR,
};

#[test]
fn agreement_is_not_drift() {
    for secs in [0, 1, -1, 3, -3, 59, -59] {
        assert_eq!(classify_drift(secs, TOL, NEAR_HOUR), Drift::None, "{secs}s should be None");
    }
}

#[test]
fn whole_hour_drifts_are_clock_offsets() {
    // Safari's real spread: 3599, 3600, 3601 — one hour either side of exact.
    for secs in [3599, 3600, 3601, -3600, 7200, -7200, 18_000, 39_600] {
        assert_eq!(
            classify_drift(secs, TOL, NEAR_HOUR),
            Drift::ClockOffset,
            "{secs}s should read as a clock offset"
        );
    }
}

#[test]
fn a_copy_is_not_hour_aligned() {
    // Sunset April 24, 2026: ~2.9 days, and not a whole number of hours.
    for secs in [250_911, 250_916, 251_084] {
        assert_eq!(
            classify_drift(secs, TOL, NEAR_HOUR),
            Drift::Copied,
            "{secs}s should read as a copy"
        );
    }
}

#[test]
fn a_shift_slightly_past_the_hour_is_still_an_offset() {
    // Safari's real spread reaches 3674; anything inside two minutes of the
    // hour is treated as the same offset.
    assert_eq!(classify_drift(3674, TOL, NEAR_HOUR), Drift::ClockOffset);
    assert_eq!(classify_drift(3605, TOL, NEAR_HOUR), Drift::ClockOffset);
    // Half an hour out is neither an offset nor agreement.
    assert_eq!(classify_drift(1800, TOL, NEAR_HOUR), Drift::Copied);
}

/// Past about a day, hour-alignment stops being evidence of anything — a copy
/// that happens to land on an exact hour boundary is a coincidence, not a
/// timezone, and there is no zone on earth that far from the machine's.
#[test]
fn a_long_hour_aligned_drift_is_still_a_copy() {
    assert_eq!(classify_drift(48 * 3600, TOL, NEAR_HOUR), Drift::Copied);
    assert_eq!(classify_drift(30 * 24 * 3600, TOL, NEAR_HOUR), Drift::Copied);
    // ...but the real zone range (up to UTC+14, and DST on top) still counts.
    assert_eq!(classify_drift(14 * 3600, TOL, NEAR_HOUR), Drift::ClockOffset);
}

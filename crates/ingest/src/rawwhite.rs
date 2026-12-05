//! Where a body's raw data REALLY tops out (#1000), shared by the pipeline (highlight reconstruction, the clip counts of Develop's decode) and the
//! library (the raw check's clip counts), which both sit above this crate.

/// The version of the rule that says where a count of clipped photosites stops: stamped on every stored count (`RawClip::rules` in the library) so a
/// count made under an older rule can be told from a current one. 0 is every count made before there was a stamp (the stated white for all bodies).
/// Raise it when [`real_top`]'s table changes in a way that moves a count.
pub const WHITE_RULES: u8 = 1;

/// Where a body's data REALLY tops out, as a raw sample value, when it is linear above the white level the file states. The Canon EOS R5
/// states 14008 (ISO 100) or 14888 (every other ISO) but its samples go on to 16382/16383, and they stay linear on the way: measured on 243 R5 raws
/// of E:\research\1000 (step1.md; R/G and B/G against each frame's own reference below the stated white, 1.000 = linear). ISO 125 to 12800 (137
/// frames): 0.994 to 1.005 through 15500-15999, within 1% to 16000. ISO 100 (59 frames): 1.003 just under the stated white, 1.010 at 14500-14999
/// (the last bin within 1%), 1.014 at 15000, 1.019 at 15500-15999: so 15000. The stated white tells the band (ISO is not on the decoded raw), so a
/// raw whose white is neither is not an R5 band we measured. Highlight reconstruction treats a channel as clipped from here, not from the stated
/// white: 0.10 EV more highlight at ISO 100 and 0.12 EV at ISO 125 and up that used to be flattened (the sensor's pile-up would give 0.16 to 0.23,
/// but the last stretch is not measured). Any other body, the 5D III included (its pile-up is 0.02 EV above its white), has none and is
/// clipped as before.
pub fn real_top(make: &str, model: &str, stated_white: u32) -> Option<u32> {
    if !has_real_top(make, model) {
        return None;
    }
    match stated_white {
        14008 => Some(15000),
        14888 => Some(16000),
        _ => None,
    }
}

/// Whether the body has an entry in [`real_top`]'s table at all (some stated white of it does). The stale test of a stored clip count asks this:
/// a count made before the table is stale only for such a body, and the 5D III and every other body keep theirs.
pub fn has_real_top(make: &str, model: &str) -> bool {
    make.trim().eq_ignore_ascii_case("canon") && model.trim().trim_start_matches("Canon").trim().eq_ignore_ascii_case("EOS R5")
}

/// A digest of what the table answers (#1038), for the look fingerprint: [`real_top`] for every stated white from 0 to 20000 of an R5, and the
/// body test for a few makes and models. The DATA the render path reads, not the source text: a comment or a refactor leaves it as it was.
pub fn table_digest() -> String {
    let mut text = String::new();
    for w in 0..=20_000u32 {
        if let Some(top) = real_top("Canon", "EOS R5", w) {
            text += &format!("{w}->{top};");
        }
    }
    for (make, model) in [("Canon", "EOS R5"), ("Canon", "Canon EOS R5"), ("Canon", "EOS 5D Mark III"), ("NIKON CORPORATION", "NIKON Z 8"), ("Sony", "ILCE-7M4")] {
        text += &format!("{make}/{model}={};", has_real_top(make, model));
    }
    crate::rendered::look_hash(0, 0, text.as_bytes())
}

/// The clip point of each colour of a raw: its stated white, or [`real_top`] of it where the body has one. `[red, green, blue]`.
pub fn clip_points(make: &str, model: &str, stated: [u32; 3]) -> [u32; 3] {
    stated.map(|w| real_top(make, model, w).unwrap_or(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_r5_has_a_real_top_per_band_and_no_other_body_does() {
        assert_eq!(real_top("Canon", "EOS R5", 14008), Some(15000));
        assert_eq!(real_top("Canon", "Canon EOS R5", 14888), Some(16000));
        assert_eq!(real_top("Canon", "EOS 5D Mark III", 11900), None);
        assert_eq!(real_top("Canon", "EOS R5", 12000), None, "an R5 with another white level: not measured");
        assert!(has_real_top("Canon", "EOS R5") && !has_real_top("Canon", "EOS 5D Mark III") && !has_real_top("NIKON CORPORATION", "NIKON Z 8"));
    }

    /// Each colour's clip point moves to the real top, and only an R5's.
    #[test]
    fn the_clip_points_of_an_r5_move_up_and_every_other_body_keeps_its_white() {
        assert_eq!(clip_points("Canon", "EOS R5", [14888; 3]), [16000; 3]);
        assert_eq!(clip_points("Canon", "EOS R5", [14008; 3]), [15000; 3]);
        assert_eq!(clip_points("Canon", "EOS 5D Mark III", [11900; 3]), [11900; 3]);
    }
}

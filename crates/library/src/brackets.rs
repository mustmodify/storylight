//! Exposure-bracket detection: the frames of one HDR set, found from capture
//! time and metered exposure so the UI can show a bracket as one picture.
//!
//! The same rules as `slcli`'s contact-sheet detection (docs/slcli.md, "Bracket
//! detection"), made a pure function over what the catalog already stores.
//!
//! A bracket is a run of frames each within `window` seconds of the one before,
//! holding at least two raws whose metered EV spans `min_span` stops or more.
//! Fixed-settings bursts never trip the span test, however fast.
//!
//! Roles (JW, 2026-09-05: a Canon R5 set is three raws plus the camera's own
//! HDR JPG):
//! - `Base`: the raw nearest the middle of the spread; the cover, and the frame
//!   an HDR merge starts from.
//! - `Wing`: any other raw. Base and wings are the *only* inputs to a merge.
//! - `Result`: everything else in the set that Storylight can read (the camera's
//!   JPG, a Photoshop file). Already a finished picture, never merged again.
//! - `Ignored`: a file Storylight cannot read, so it pretends the file does not
//!   exist (JW, 2026-09-05). Today that is Lightroom's merged `-HDR.dng` /
//!   `-Pano.dng`: rawler 0.8 reads their header and 256 px thumbnail but not the
//!   JPEG XL half-float pixels Lightroom 14 and later writes, so Develop and a
//!   merge cannot open them. It is in no set, counts toward no set's size, and
//!   the UI hides it. When the decoder can read them, drop
//!   [`is_unreadable_output`] and they become ordinary `Result` frames.

use std::collections::HashMap;

use serde::Serialize;

/// Beyond this a run is a burst that happened to drift in exposure, not a
/// bracket: no camera brackets more than nine frames.
const MAX_LEN: usize = 9;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Base,
    Wing,
    Result,
    Ignored,
}

/// A frame's place in its bracket.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct BracketTag {
    /// The set's first frame by name: stable while the set's membership is.
    pub id: String,
    pub role: Role,
    /// Frames in the set, results included.
    pub size: usize,
}

impl BracketTag {
    /// Whether an HDR merge may read this frame.
    pub fn mergeable(&self) -> bool {
        matches!(self.role, Role::Base | Role::Wing)
    }
}

/// What detection needs to know about one frame.
#[derive(Clone, Debug)]
pub struct Shot {
    pub filename: String,
    /// Capture time, unix seconds.
    pub epoch: i64,
    pub raw: bool,
    /// Metered EV at ISO 100 ([`crate::rawcheck::ev100`]); None when unknown.
    pub ev: Option<f64>,
}

/// A merged or edited output that sits beside its inputs by name
/// (`_T1A5937-HDR.dng`), even when its extension is a raw one.
fn is_derived_name(filename: &str) -> bool {
    let stem = filename.rsplit_once('.').map_or(filename, |(s, _)| s).to_ascii_lowercase();
    stem.ends_with("-hdr") || stem.ends_with("-pano") || stem.contains("-edit")
}

/// A Lightroom-style merged DNG: a derived name with a DNG extension. Storylight
/// cannot decode the pixels of the ones Lightroom 14 and later writes (JPEG XL,
/// half-float: rawler 0.8 fails on them), so it treats them as not there at all.
/// A derived name with a readable extension (`-HDR.jpg`) is an ordinary `Result`.
pub fn is_unreadable_output(filename: &str) -> bool {
    is_derived_name(filename) && filename.to_ascii_lowercase().ends_with(".dng")
}

/// Tag every bracket among `shots`. Frames in no bracket are absent from the
/// result. `window` is the most seconds between neighbours of one set.
pub fn detect(shots: &[Shot], window: i64, min_span: f64) -> HashMap<String, BracketTag> {
    let mut out = HashMap::new();
    let mut sorted: Vec<&Shot> = Vec::new();
    for s in shots {
        if is_unreadable_output(&s.filename) {
            // Ignored, and not part of any run: it must not bridge or pad a set.
            out.insert(s.filename.clone(), BracketTag { id: String::new(), role: Role::Ignored, size: 0 });
        } else {
            sorted.push(s);
        }
    }
    sorted.sort_by(|a, b| a.epoch.cmp(&b.epoch).then_with(|| a.filename.cmp(&b.filename)));

    let mut i = 0;
    while i < sorted.len() {
        let mut j = i + 1;
        while j < sorted.len() && sorted[j].epoch - sorted[j - 1].epoch <= window {
            j += 1;
        }
        if (2..=MAX_LEN).contains(&(j - i)) {
            tag_run(&sorted[i..j], min_span, &mut out);
        }
        i = j;
    }
    out
}

/// Decide whether one time-run is a bracket and, if so, label its frames.
fn tag_run(run: &[&Shot], min_span: f64, out: &mut HashMap<String, BracketTag>) {
    let inputs: Vec<usize> =
        (0..run.len()).filter(|&k| run[k].raw && !is_derived_name(&run[k].filename)).collect();
    if inputs.len() < 2 {
        return;
    }
    let Some(evs) = inputs.iter().map(|&k| run[k].ev).collect::<Option<Vec<f64>>>() else {
        return;
    };
    let lo = evs.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = evs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if hi - lo < min_span {
        return;
    }
    let median = {
        let mut s = evs.clone();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        s[s.len() / 2]
    };
    let base = inputs
        .iter()
        .zip(&evs)
        .min_by(|(_, a), (_, b)| (*a - median).abs().partial_cmp(&(*b - median).abs()).unwrap())
        .map(|(&k, _)| k);

    let id = run.iter().map(|s| s.filename.as_str()).min().unwrap_or_default().to_string();
    for (k, s) in run.iter().enumerate() {
        let role = if !inputs.contains(&k) {
            Role::Result
        } else if Some(k) == base {
            Role::Base
        } else {
            Role::Wing
        };
        out.insert(s.filename.clone(), BracketTag { id: id.clone(), role, size: run.len() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(name: &str, epoch: i64, raw: bool, ev: Option<f64>) -> Shot {
        Shot { filename: name.into(), epoch, raw, ev }
    }

    /// Three raws two stops apart plus the camera's JPG: one set of four.
    fn r5_set(first: u32, t: i64, ev: f64) -> Vec<Shot> {
        vec![
            shot(&format!("_T1A{first}.CR3"), t, true, Some(ev)),
            shot(&format!("_T1A{}.CR3", first + 1), t + 1, true, Some(ev + 2.0)),
            shot(&format!("_T1A{}.CR3", first + 2), t + 2, true, Some(ev - 2.0)),
            shot(&format!("_T1A{}.JPG", first + 3), t + 2, false, None),
        ]
    }

    #[test]
    fn three_raws_and_the_cameras_jpg_are_one_bracket_with_the_middle_raw_as_base() {
        let tags = detect(&r5_set(5811, 1000, 8.0), 2, 1.0);
        assert_eq!(tags.len(), 4);
        assert_eq!(tags["_T1A5811.CR3"].role, Role::Base);
        assert_eq!(tags["_T1A5812.CR3"].role, Role::Wing);
        assert_eq!(tags["_T1A5813.CR3"].role, Role::Wing);
        assert_eq!(tags["_T1A5814.JPG"].role, Role::Result);
        assert!(!tags["_T1A5814.JPG"].mergeable());
        assert!(tags["_T1A5812.CR3"].mergeable());
        assert!(tags.values().all(|t| t.size == 4 && t.id == "_T1A5811.CR3"));
    }

    #[test]
    fn back_to_back_sets_a_few_seconds_apart_stay_separate() {
        let mut shots = r5_set(5811, 1000, 8.0);
        shots.extend(r5_set(5815, 1010, 9.0));
        let tags = detect(&shots, 2, 1.0);
        assert_eq!(tags.len(), 8);
        assert_ne!(tags["_T1A5811.CR3"].id, tags["_T1A5815.CR3"].id);
    }

    #[test]
    fn a_burst_at_fixed_exposure_is_not_a_bracket() {
        let burst: Vec<Shot> =
            (0..5).map(|i| shot(&format!("IMG_{i}.CR3"), 1000 + i, true, Some(8.0))).collect();
        assert!(detect(&burst, 2, 1.0).is_empty());
    }

    #[test]
    fn a_lightroom_merged_dng_is_ignored_not_counted_and_never_merged() {
        let mut shots = r5_set(5937, 1000, 8.0);
        shots.push(shot("_T1A5937-HDR.dng", 1002, true, Some(8.0)));
        let tags = detect(&shots, 2, 1.0);
        assert_eq!(tags["_T1A5937-HDR.dng"].role, Role::Ignored);
        assert!(!tags["_T1A5937-HDR.dng"].mergeable());
        assert_eq!(tags["_T1A5937.CR3"].size, 4, "the set is the three raws and the JPG: the DNG is not in it");
        assert_eq!(tags.values().filter(|t| t.mergeable()).count(), 3);
    }

    #[test]
    fn an_hdr_named_file_the_app_can_read_is_still_a_result() {
        let mut shots = r5_set(5937, 1000, 8.0);
        shots.push(shot("_T1A5937-HDR.jpg", 1002, false, None));
        let tags = detect(&shots, 2, 1.0);
        assert_eq!(tags["_T1A5937-HDR.jpg"].role, Role::Result);
    }

    #[test]
    fn an_ignored_file_alone_does_not_make_a_bracket() {
        let tags = detect(&[shot("A-HDR.dng", 1000, true, Some(8.0))], 2, 1.0);
        assert_eq!(tags.len(), 1);
        assert_eq!(tags["A-HDR.dng"].role, Role::Ignored);
    }

    #[test]
    fn a_run_longer_than_nine_frames_is_a_drifting_burst() {
        let long: Vec<Shot> = (0..12)
            .map(|i| shot(&format!("IMG_{i}.CR3"), 1000 + i, true, Some(8.0 + i as f64)))
            .collect();
        assert!(detect(&long, 2, 1.0).is_empty());
    }

    #[test]
    fn a_frame_without_exposure_data_defeats_its_run() {
        let mut shots = r5_set(5811, 1000, 8.0);
        shots[1].ev = None;
        assert!(detect(&shots, 2, 1.0).is_empty());
    }
}

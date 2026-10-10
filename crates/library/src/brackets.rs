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
//!   exist (JW, 2026-09-05). Today that is a Lightroom merged `-HDR.dng` /
//!   `-Pano.dng` whose pixels rawler 0.8 cannot decode: rawler reads their header
//!   and 256 px thumbnail but not the JPEG XL half-float pixels Lightroom 14 and
//!   later writes, so Develop and a merge cannot open them. It is in no set,
//!   counts toward no set's size, and the UI hides it. JW (2026-09-06: "show it")
//!   wants one that CAN be read, such as a Lightroom 12.5 merge (Deflate float),
//!   shown: the caller checks the file's header ([`Shot::unreadable`]) and a
//!   readable one is an ordinary `Result`.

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
    /// The frame's metered EV at ISO 100 ([`crate::rawcheck::ev100`]; a darker frame has the
    /// higher number), so the merge screen can label a source by its offset from the Base
    /// (`-2 EV`, `0`, `+2 EV`) without reading the file. `None` when the header had none.
    pub ev: Option<f64>,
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
    /// The caller checked the file and Storylight cannot read its pixels (see
    /// [`is_unreadable_output`]). Only meaningful for a derived `.dng`.
    pub unreadable: bool,
    /// The camera blended several exposures into this frame (#716): it is not one exposure of a bracket, so detection
    /// leaves it out of every run and gives it no tag.
    pub multi: bool,
}

/// A merged or edited output that sits beside its inputs by name
/// (`_T1A5937-HDR.dng`), even when its extension is a raw one.
fn is_derived_name(filename: &str) -> bool {
    let stem = filename.rsplit_once('.').map_or(filename, |(s, _)| s).to_ascii_lowercase();
    stem.ends_with("-hdr") || stem.ends_with("-pano") || stem.contains("-edit")
}

/// A Lightroom-style merged DNG: a derived name with a DNG extension. Whether
/// Storylight can read its pixels is not known from the name; the caller asks the
/// file (`ingest::capture::dng_pixels_readable`) and sets [`Shot::unreadable`].
pub fn is_derived_dng(filename: &str) -> bool {
    is_derived_name(filename) && filename.to_ascii_lowercase().ends_with(".dng")
}

/// A derived DNG whose pixels Storylight cannot read: the ones Lightroom 14 and
/// later write (JPEG XL, half-float: rawler 0.8 fails on them). It is treated as
/// not there at all. One it CAN read (a Lightroom 12.5 merge) and any derived file
/// with a readable extension (`-HDR.jpg`) is an ordinary `Result`.
pub fn is_unreadable_output(shot: &Shot) -> bool {
    shot.unreadable && is_derived_dng(&shot.filename)
}

/// The detection constants, shared by the scan's clustering and `library_brackets`
/// so the two cannot drift: at most this many seconds between neighbours of one
/// set, and at least this many stops between its darkest and brightest raw.
pub const WINDOW_SECS: i64 = 2;
pub const MIN_SPAN_EV: f64 = 1.0;

/// A `Shot` from the facts the catalog or the fingerprint cache holds.
pub fn shot_of(filename: &str, epoch: i64, raw: bool, ev: Option<f64>, unreadable: bool) -> Shot {
    Shot { filename: filename.to_string(), epoch, raw, ev, unreadable, multi: false }
}

/// The `Shot`s of a scan's frames (capture time, raw flag and metered EV come
/// from the fingerprint).
pub fn shots_of_frames(frames: &[crate::Frame]) -> Vec<Shot> {
    frames
        .iter()
        .map(|f| Shot { multi: storylight_ingest::multiexp::marker(&f.path).is_some(), ..shot_of(&f.filename, f.epoch, f.raw, f.ev, f.unreadable) })
        .collect()
}

/// Tag every bracket among `shots`. Frames in no bracket are absent from the
/// result. `window` is the most seconds between neighbours of one set.
pub fn detect(shots: &[Shot], window: i64, min_span: f64) -> HashMap<String, BracketTag> {
    let mut out = HashMap::new();
    let mut sorted: Vec<&Shot> = Vec::new();
    for s in shots {
        if s.multi {
            // A blend of several exposures is one picture, not a bracket's exposure (#716); it must not bridge or pad a run.
            continue;
        }
        if is_unreadable_output(s) {
            // Ignored, and not part of any run: it must not bridge or pad a set.
            out.insert(s.filename.clone(), BracketTag { id: String::new(), role: Role::Ignored, size: 0, ev: None });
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
    // An EV that is not a finite number (NaN, +/-inf) is no exposure data, like a
    // missing one: the run is not a bracket (and the sorts below never see it, #527).
    let Some(evs) = inputs.iter().map(|&k| run[k].ev.filter(|e| e.is_finite())).collect::<Option<Vec<f64>>>() else {
        return;
    };
    let lo = evs.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = evs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if hi - lo < min_span {
        return;
    }
    let median = {
        let mut s = evs.clone();
        s.sort_by(|a, b| a.total_cmp(b));
        s[s.len() / 2]
    };
    let base = inputs
        .iter()
        .zip(&evs)
        .min_by(|(_, a), (_, b)| (*a - median).abs().total_cmp(&(*b - median).abs()))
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
        out.insert(s.filename.clone(), BracketTag { id: id.clone(), role, size: run.len(), ev: s.ev.filter(|e| e.is_finite()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(name: &str, epoch: i64, raw: bool, ev: Option<f64>) -> Shot {
        Shot { filename: name.into(), epoch, raw, ev, unreadable: false, multi: false }
    }

    /// The merge screen labels each source by its offset from the Base, so a tag carries
    /// its frame's EV (a darker frame has the higher number).
    #[test]
    fn a_tag_carries_its_frames_ev() {
        let shots = vec![
            shot("a.cr3", 100, true, Some(8.0)),
            shot("b.cr3", 101, true, Some(10.0)),
            shot("c.cr3", 102, true, Some(6.0)),
            shot("d.jpg", 103, false, None),
        ];
        let tags = detect(&shots, WINDOW_SECS, MIN_SPAN_EV);
        assert_eq!(tags["a.cr3"].ev, Some(8.0));
        assert_eq!(tags["b.cr3"].ev, Some(10.0));
        assert_eq!(tags["c.cr3"].ev, Some(6.0));
        assert_eq!(tags["d.jpg"].ev, None, "a finished picture has no metered EV");
    }

    /// A derived DNG whose pixels the caller found unreadable (Lightroom 14+'s JPEG XL).
    fn unreadable(name: &str, epoch: i64) -> Shot {
        Shot { unreadable: true, ..shot(name, epoch, true, Some(8.0)) }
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
    fn a_lightroom_merged_dng_that_cannot_be_read_is_ignored_not_counted_and_never_merged() {
        let mut shots = r5_set(5937, 1000, 8.0);
        shots.push(unreadable("_T1A5937-HDR.dng", 1002));
        let tags = detect(&shots, 2, 1.0);
        assert_eq!(tags["_T1A5937-HDR.dng"].role, Role::Ignored);
        assert!(!tags["_T1A5937-HDR.dng"].mergeable());
        assert_eq!(tags["_T1A5937.CR3"].size, 4, "the set is the three raws and the JPG: the DNG is not in it");
        assert_eq!(tags.values().filter(|t| t.mergeable()).count(), 3);
    }

    /// #716: an in-camera multiple exposure sitting among a bracket's frames is in no run and carries no tag, and the
    /// bracket is what it was without it.
    #[test]
    fn a_multiple_exposure_is_never_taken_into_a_bracket() {
        let mut shots = r5_set(5937, 1000, 8.0);
        let without = detect(&shots, 2, 1.0);
        shots.push(Shot { multi: true, ..shot("_T1A5940.CR3", 1002, true, Some(8.0)) });
        let with = detect(&shots, 2, 1.0);
        assert!(!with.contains_key("_T1A5940.CR3"), "no tag at all");
        assert_eq!(with.len(), without.len());
        assert_eq!(with["_T1A5937.CR3"].size, without["_T1A5937.CR3"].size, "it does not pad the set");
        // Alone, or beside a lone neighbour it would otherwise have made a pair with, it makes nothing.
        let pair = [shot("a.cr3", 100, true, Some(8.0)), Shot { multi: true, ..shot("b.cr3", 101, true, Some(11.0)) }];
        assert!(detect(&pair, 2, 1.0).is_empty());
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
        let tags = detect(&[unreadable("A-HDR.dng", 1000)], 2, 1.0);
        assert_eq!(tags.len(), 1);
        assert_eq!(tags["A-HDR.dng"].role, Role::Ignored);
    }

    /// JW, 2026-09-06: "show it". A derived DNG that Storylight CAN read (a Lightroom
    /// 12.5 merge: DNG 1.4, Deflate float) is hidden by nothing but its name before.
    #[test]
    fn a_lightroom_merged_dng_that_can_be_read_is_an_ordinary_result_in_its_bracket() {
        let mut shots = r5_set(5937, 1000, 8.0);
        shots.push(shot("_T1A5937-HDR.dng", 1002, true, Some(8.0)));
        let tags = detect(&shots, 2, 1.0);
        assert_eq!(tags["_T1A5937-HDR.dng"].role, Role::Result, "readable: shown as a finished picture of the set");
        assert!(!tags["_T1A5937-HDR.dng"].mergeable(), "a merged DNG is never merge input");
        assert_eq!(tags["_T1A5937-HDR.dng"].size, 5, "it counts in the set: three raws, the JPG and the DNG");
        assert_eq!(tags["_T1A5937.CR3"].size, 5);
        assert_eq!(tags.values().filter(|t| t.mergeable()).count(), 3, "still only the three raws are merge input");
        assert_eq!(tags["_T1A5937.CR3"].role, Role::Base, "the base is unchanged");
    }

    #[test]
    fn a_readable_derived_dng_alone_is_in_no_bracket() {
        assert!(detect(&[shot("A-HDR.dng", 1000, true, Some(8.0))], 2, 1.0).is_empty());
    }

    #[test]
    fn the_unreadable_flag_only_matters_for_a_derived_name() {
        // An ordinary raw the caller could not read is not "Ignored" by this module.
        let mut shots = r5_set(5811, 1000, 8.0);
        shots[3] = Shot { unreadable: true, ..shot("_T1A5814.JPG", 1002, false, None) };
        let tags = detect(&shots, 2, 1.0);
        assert_eq!(tags["_T1A5814.JPG"].role, Role::Result);
    }

    #[test]
    fn a_run_longer_than_nine_frames_is_a_drifting_burst() {
        let long: Vec<Shot> = (0..12)
            .map(|i| shot(&format!("IMG_{i}.CR3"), 1000 + i, true, Some(8.0 + i as f64)))
            .collect();
        assert!(detect(&long, 2, 1.0).is_empty());
    }

    /// An EV that is NaN or infinite (a lens reporting f/0, a shutter of 1/0) once
    /// panicked the sort in `tag_run`, so the command failed and that collection
    /// silently got no brackets (#527). It is a frame without exposure data.
    #[test]
    fn a_frame_whose_exposure_is_not_a_number_defeats_its_run_instead_of_panicking() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut shots = r5_set(5811, 1000, 8.0);
            shots[1].ev = Some(bad);
            assert!(detect(&shots, 2, 1.0).is_empty(), "{bad}");
        }
        // The set without the bad frame is still a bracket.
        let mut shots = r5_set(5811, 1000, 8.0);
        shots.remove(1);
        assert_eq!(detect(&shots, 2, 1.0).len(), 3);
    }

    #[test]
    fn a_frame_without_exposure_data_defeats_its_run() {
        let mut shots = r5_set(5811, 1000, 8.0);
        shots[1].ev = None;
        assert!(detect(&shots, 2, 1.0).is_empty());
    }
}

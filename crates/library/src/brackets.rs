//! Exposure-bracket detection: the frames of one HDR set, found from capture
//! time and metered exposure so the UI can show a bracket as one picture.
//!
//! The same rules as `slcli`'s contact-sheet detection (docs/slcli.md, "Bracket
//! detection"), made a pure function over what the catalog already stores.
//!
//! A bracket is a run of frames each within `window` seconds of the one before,
//! holding at least two raws whose metered EV spans `min_span` stops or more,
//! and no two of them at the same exposure. Fixed-settings bursts never trip
//! the span test, however fast; a burst whose exposure the camera moves in pairs
//! (auto ISO) is caught by the repeated-exposure rule (#748).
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
    /// #1113: what gets one flag and counts once. The Base's filename on every member of the set's unit (its raws and our
    /// own merged DNGs), empty on everything else (the camera's JPG is its own photo). A set has a unit only with
    /// [`MIN_UNIT_RAWS`] raws or a merge of ours: two raws a stop apart may be a retake.
    pub unit: String,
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
    /// The ISO the frame was shot at; None when the header had none. A bracket varies the shutter (or the aperture),
    /// never the ISO (#748).
    pub iso: Option<u32>,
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
    // our own second and later merges are numbered (`-SL-HDR-2`, `pipeline::unique_dng_path`)
    let numbered = stem.rsplit_once("-sl-hdr-").is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    stem.ends_with("-hdr") || stem.ends_with("-pano") || stem.contains("-edit") || numbered
}

/// A merge Storylight wrote: `<base>-SL-HDR.dng`, `-SL-HDR-2.dng` and up (`pipeline::unique_dng_path`).
pub fn is_our_merge(filename: &str) -> bool {
    let name = filename.to_ascii_lowercase();
    let Some(stem) = name.strip_suffix(".dng") else { return false };
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    stem.ends_with("-sl-hdr") || stem.ends_with("-sl-hdr-")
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
/// The least two raws of one bracket differ in metered EV: a repeated exposure is a burst, not a bracket (#748).
pub const MIN_EV_APART: f64 = 0.5;
/// The least raws that make a set one photo for flags and counts, unless it holds a merge of ours (#1113).
pub const MIN_UNIT_RAWS: usize = 3;

/// A `Shot` from the facts the catalog or the fingerprint cache holds.
pub fn shot_of(filename: &str, epoch: i64, raw: bool, ev: Option<f64>, unreadable: bool) -> Shot {
    Shot { filename: filename.to_string(), epoch, raw, ev, iso: None, unreadable, multi: false }
}

/// The `Shot`s of a scan's frames (capture time, raw flag and metered EV come
/// from the fingerprint).
pub fn shots_of_frames(frames: &[crate::Frame]) -> Vec<Shot> {
    frames
        .iter()
        .map(|f| Shot { iso: f.iso, multi: storylight_ingest::multiexp::marker(&f.path).is_some(), ..shot_of(&f.filename, f.epoch, f.raw, f.ev, f.unreadable) })
        .collect()
}

/// Tag every bracket among `shots`. Frames in no bracket are absent from the
/// result. `window` is the most seconds between neighbours of one set.
pub fn detect(shots: &[Shot], window: i64, min_span: f64) -> HashMap<String, BracketTag> {
    detect_with(shots, window, min_span, Rules::DEFAULT)
}

/// The extra rules a run must meet to be a bracket, on top of the span (#748).
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// Every raw at the same ISO. Measured on JW's catalog (2026-10-11) and NOT used: his older body brackets with
    /// auto ISO, so real three-frame AEB sets change ISO.
    pub one_iso: bool,
    /// No two raws within [`MIN_EV_APART`] of each other: a burst repeats exposures, a bracket never does.
    pub distinct_ev: bool,
}

impl Rules {
    /// What detection does.
    pub const DEFAULT: Rules = Rules { one_iso: false, distinct_ev: true };
    /// The detection before #748.
    pub const OLD: Rules = Rules { one_iso: false, distinct_ev: false };
    /// Both rules, to count what one ISO would have cost.
    pub const BOTH: Rules = Rules { one_iso: true, distinct_ev: true };
}

/// [`detect`] with other rules, so a tool can count what they change on a real catalog.
pub fn detect_with(shots: &[Shot], window: i64, min_span: f64, rules: Rules) -> HashMap<String, BracketTag> {
    let mut out = HashMap::new();
    let mut sorted: Vec<&Shot> = Vec::new();
    for s in shots {
        if s.multi {
            // A blend of several exposures is one picture, not a bracket's exposure (#716); it must not bridge or pad a run.
            continue;
        }
        if is_unreadable_output(s) {
            // Ignored, and not part of any run: it must not bridge or pad a set.
            out.insert(s.filename.clone(), BracketTag { id: String::new(), role: Role::Ignored, size: 0, ev: None, unit: String::new() });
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
            tag_run(&sorted[i..j], min_span, rules, &mut out);
        }
        i = j;
    }
    out
}

/// Decide whether one time-run is a bracket and, if so, label its frames.
fn tag_run(run: &[&Shot], min_span: f64, rules: Rules, out: &mut HashMap<String, BracketTag>) {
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
    if rules.one_iso {
        // A frame whose ISO the header did not give says nothing either way.
        let mut isos = inputs.iter().filter_map(|&k| run[k].iso);
        if let Some(first) = isos.next() {
            if isos.any(|i| i != first) {
                return;
            }
        }
    }
    if rules.distinct_ev {
        // No repeated exposure: every raw is at least MIN_EV_APART from every other (the camera moves a burst's exposure
        // in pairs under auto ISO; a bracket never repeats one).
        let mut sorted = evs.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        if sorted.windows(2).any(|w| w[1] - w[0] < MIN_EV_APART - 1e-9) {
            return;
        }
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
    let has_unit = inputs.len() >= MIN_UNIT_RAWS || run.iter().any(|s| is_our_merge(&s.filename));
    let unit = base.filter(|_| has_unit).map(|k| run[k].filename.clone()).unwrap_or_default();
    for (k, s) in run.iter().enumerate() {
        let unit = if inputs.contains(&k) || is_our_merge(&s.filename) { unit.clone() } else { String::new() };
        let role = if !inputs.contains(&k) {
            Role::Result
        } else if Some(k) == base {
            Role::Base
        } else {
            Role::Wing
        };
        out.insert(s.filename.clone(), BracketTag { id: id.clone(), role, size: run.len(), ev: s.ev.filter(|e| e.is_finite()), unit });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(name: &str, epoch: i64, raw: bool, ev: Option<f64>) -> Shot {
        Shot { filename: name.into(), epoch, raw, ev, iso: None, unreadable: false, multi: false }
    }

    /// A shot with its ISO, for the rules about one ISO.
    fn iso_shot(name: &str, epoch: i64, ev: f64, iso: u32) -> Shot {
        Shot { iso: Some(iso), ..shot(name, epoch, true, Some(ev)) }
    }

    /// #748, JW's 7:49pm garden stack: seven raws in under four seconds, auto ISO 12800/8000/10000,
    /// the exposures in pairs. Its metered EVs span two stops, so the old span test called it an HDR 7.
    #[test]
    fn an_auto_iso_stage_burst_is_not_a_bracket() {
        let burst = vec![
            iso_shot("_T1A6180.CR3", 100, -0.68, 12800),
            iso_shot("_T1A6181.CR3", 100, -0.68, 12800),
            iso_shot("_T1A6182.CR3", 101, 1.32, 8000),
            iso_shot("_T1A6183.CR3", 101, 1.32, 8000),
            iso_shot("_T1A6184.CR3", 102, 0.68, 10000),
            iso_shot("_T1A6185.CR3", 102, 0.68, 10000),
            iso_shot("_T1A6186.CR3", 103, -0.68, 12800),
        ];
        assert!(detect(&burst, WINDOW_SECS, MIN_SPAN_EV).is_empty(), "the repeated exposures leave it alone");
        assert!(!detect_with(&burst, WINDOW_SECS, MIN_SPAN_EV, Rules::OLD).is_empty(), "the rules before #748 took it for a bracket");
    }

    /// A repeated exposure is a burst. A changed ISO alone is not (#748 measured: JW's older body brackets with auto ISO,
    /// so a real three-frame AEB set changes ISO as it steps), though the option to require one ISO stays for counting.
    #[test]
    fn a_repeated_exposure_is_not_a_bracket_but_a_changed_iso_is_allowed() {
        let repeated = vec![iso_shot("a.CR3", 100, 8.0, 100), iso_shot("b.CR3", 101, 10.0, 100), iso_shot("c.CR3", 102, 10.2, 100)];
        assert!(detect(&repeated, WINDOW_SECS, MIN_SPAN_EV).is_empty(), "0.2 stop apart is a repeat");
        // bh1a2402-2404: ISO 250/125/250, EV 14.97/15.97/13.97: a real AEB set under auto ISO
        let aeb = vec![iso_shot("bh1a2402.CR3", 100, 14.97, 250), iso_shot("bh1a2403.CR3", 101, 15.97, 125), iso_shot("bh1a2404.CR3", 102, 13.97, 250)];
        assert_eq!(detect(&aeb, WINDOW_SECS, MIN_SPAN_EV).len(), 3, "an auto-ISO AEB set stays a bracket");
        assert!(detect_with(&aeb, WINDOW_SECS, MIN_SPAN_EV, Rules::BOTH).is_empty(), "one ISO would have dropped it");
    }

    /// The R5's in-camera set stays a bracket: one ISO, three exposures 2 stops apart, and the camera's JPG.
    #[test]
    fn a_real_set_at_one_iso_is_still_a_bracket() {
        let set = vec![
            iso_shot("_T1A8073.CR3", 100, 8.0, 100),
            iso_shot("_T1A8074.CR3", 100, 10.0, 100),
            iso_shot("_T1A8075.CR3", 101, 6.0, 100),
            shot("_T1A8076.JPG", 101, false, None),
        ];
        let tags = detect(&set, WINDOW_SECS, MIN_SPAN_EV);
        assert_eq!(tags.len(), 4, "{tags:?}");
        assert_eq!(tags["_T1A8073.CR3"].role, Role::Base);
        // exactly half a stop apart is still distinct
        let half = vec![iso_shot("a.CR3", 100, 8.0, 100), iso_shot("b.CR3", 101, 8.5, 100), iso_shot("c.CR3", 102, 9.0, 100)];
        assert_eq!(detect(&half, WINDOW_SECS, MIN_SPAN_EV).len(), 3);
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

    /// #1113: a second merge of a bracket is named -SL-HDR-2.dng (`unique_dng_path`). It is an output like the first, not a raw of the set, so the
    /// bracket stays detected.
    #[test]
    fn a_second_merge_keeps_the_bracket_detected() {
        for merged in ["a-SL-HDR-2.dng", "a-SL-HDR-3.DNG", "a-SL-HDR-12.dng"] {
            let set = vec![
                iso_shot("a.CR3", 100, 8.0, 100),
                iso_shot("b.CR3", 100, 10.0, 100),
                iso_shot("c.CR3", 101, 6.0, 100),
                iso_shot("a-SL-HDR.dng", 100, 8.0, 100),
                iso_shot(merged, 100, 8.0, 100),
            ];
            let tags = detect(&set, WINDOW_SECS, MIN_SPAN_EV);
            assert_eq!(tags.len(), 5, "{merged}: {tags:?}");
            assert_eq!((tags[merged].role, tags["a.CR3"].role), (Role::Result, Role::Base), "{merged}");
        }
        assert!(!is_derived_dng("IMG-2.dng") && !is_derived_dng("a-SL-HDR-b.dng"), "only our numbered name");
    }

    /// #1113 (JW: "it's 2"): three raws and their merges are one photo; the camera's JPG is its own.
    #[test]
    fn a_unit_is_the_raws_and_our_merges_never_the_cameras_jpg() {
        let set = vec![
            iso_shot("a.CR3", 100, 8.0, 100),
            iso_shot("b.CR3", 100, 10.0, 100),
            iso_shot("c.CR3", 101, 6.0, 100),
            shot("d.JPG", 101, false, None),
            iso_shot("a-SL-HDR.dng", 100, 8.0, 100),
            iso_shot("a-SL-HDR-2.dng", 100, 8.0, 100),
            iso_shot("a-HDR.dng", 100, 8.0, 100),
        ];
        let tags = detect(&set, WINDOW_SECS, MIN_SPAN_EV);
        let units: Vec<&str> = ["a.CR3", "b.CR3", "c.CR3", "a-SL-HDR.dng", "a-SL-HDR-2.dng", "d.JPG", "a-HDR.dng"].iter().map(|n| tags[*n].unit.as_str()).collect();
        assert_eq!(units, ["a.CR3", "a.CR3", "a.CR3", "a.CR3", "a.CR3", "", ""]);
    }

    /// Two raws may be "took it, fixed the exposure, took it again": no unit until there is a merge of ours.
    #[test]
    fn two_raws_are_a_unit_only_with_a_merge_of_ours() {
        let mut set = vec![iso_shot("a.CR3", 100, 8.0, 100), iso_shot("b.CR3", 101, 10.0, 100)];
        let tags = detect(&set, WINDOW_SECS, MIN_SPAN_EV);
        assert!(tags.len() == 2 && tags.values().all(|t| t.unit.is_empty()), "{tags:?}");
        set.push(iso_shot("a-SL-HDR.dng", 100, 8.0, 100));
        let tags = detect(&set, WINDOW_SECS, MIN_SPAN_EV);
        assert!(!tags["a.CR3"].unit.is_empty() && tags.values().all(|t| t.unit == tags["a.CR3"].unit), "{tags:?}");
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

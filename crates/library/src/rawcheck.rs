//! Which blown measure a frame is judged on, and the chore that checks the
//! raws the preview flagged.
//!
//! JW's rulings (2026-08-30, docs/old/decisions-2026-10.md): the raw's own
//! measure ([`crate::rawclip`]) when there is one, otherwise the preview's
//! ([`crate::blown`]). The camera's JPEG clips before the raw does, so only
//! frames the preview flagged are checked; a frame the preview shows clean is
//! taken as clean in the raw too. Frames of one stack shot at the same exposure
//! are not each checked: the worst in the preview goes first, and what it shows
//! is carried to its siblings, marked as inferred and naming the frame it came
//! from, never as measured.
//!
//! A frame's raw verdict lives in its analysis record ([`RawBlown`]), next to
//! the preview's numbers, so measurement stays measurement and the choice is
//! made here, when scoring ([`blown_for_scoring`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::analysis;
use crate::blown::BlownArea;
use crate::rawclip::RawClip;
use crate::rubric::blown::score_area;

/// Two frames whose exposure (EV at ISO 100) differs by no more than this are
/// at the same exposure, and one's raw may speak for the other. A third of a
/// stop, the smallest step a camera's bracket takes, so a bracket's frames are
/// never mixed.
pub const SAME_EXPOSURE_STOPS: f64 = 1.0 / 3.0;

/// A measured frame speaks for its siblings as clean only when its raw would
/// still grade clean with this many times its blown area. Measured on the
/// Witchy shoot (2026-08-30): without the margin, 2 of 231 frames inferred
/// clean were clipped in their own raw (grades 3.4 and 3.7, from a source at
/// 0.97% blown, largest patch 0.17%); with it, none of 215, for 109 decodes
/// instead of 93.
pub const CLEAN_MARGIN: f32 = 2.0;

/// A sibling of a frame found clipped in the raw is taken as likely clipped
/// when its preview grade is at most this much better than that frame's.
pub const SIMILAR_GRADE: f32 = 0.5;

/// A frame's blown area in the raw, as its analysis record keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum RawBlown {
    /// Counted on this frame's own sensor plane.
    Measured { clip: RawClip },
    /// Not counted. `from`, in the same stack at the same exposure with at
    /// least as much blown in its preview, is clean in its raw, so this frame
    /// is taken as clean too. `clip` is `from`'s count: this frame has no more.
    InferredClean { from: String, clip: RawClip },
    /// Not counted. `from`, in the same stack at the same exposure with a
    /// similar preview, is clipped in its raw, so this frame probably is. It is
    /// judged on its preview until its own raw is checked (later, at a lower
    /// priority).
    LikelyClipped { from: String },
    /// The file has no raw this can count (a JPEG or TIFF, a DNG or other
    /// non-Bayer raw, or one the decoder refused): its preview is all there is.
    Unavailable,
}

/// Where the blown area a frame is judged on came from.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlownSource {
    /// The frame's own raw.
    Raw,
    /// Another frame's raw (`RawBlown::InferredClean`).
    RawInferred { from: String },
    /// The camera's embedded preview. `likely_clipped_from` names the frame
    /// whose raw makes this one likely clipped too.
    Preview { likely_clipped_from: Option<String> },
}

impl BlownSource {
    /// A few words for the issue text: what the numbers were measured on.
    pub fn short(&self) -> String {
        match self {
            BlownSource::Raw => "raw".into(),
            BlownSource::RawInferred { from } => format!("raw of {from} (inferred, not this frame's own)"),
            BlownSource::Preview { likely_clipped_from: None } => "camera preview".into(),
            BlownSource::Preview { likely_clipped_from: Some(f) } => format!("camera preview (raw likely clipped too, inferred from {f})"),
        }
    }

    /// A short phrase for the Analysis view, the issue text and the MCP tools.
    pub fn describe(&self) -> String {
        match self {
            BlownSource::Raw => "raw (measured on this frame's sensor data)".into(),
            BlownSource::RawInferred { from } => format!("raw, inferred from {from} (not measured on this frame)"),
            BlownSource::Preview { likely_clipped_from: None } => "camera preview".into(),
            BlownSource::Preview { likely_clipped_from: Some(f) } => {
                format!("camera preview; the raw is likely clipped too, inferred from {f} (its own raw check is queued)")
            }
        }
    }
}

/// The blown area a frame is judged on, and where it came from: the raw's
/// when the record has one (measured, or inferred clean from a sibling),
/// otherwise the preview's. `None` when neither has been measured.
pub(crate) fn blown_for_scoring(m: &analysis::Measured) -> Option<(BlownArea, BlownSource)> {
    match &m.raw_blown {
        Some(RawBlown::Measured { clip }) => Some((clip.as_area(), BlownSource::Raw)),
        Some(RawBlown::InferredClean { from, clip }) => Some((clip.as_area(), BlownSource::RawInferred { from: from.clone() })),
        Some(RawBlown::LikelyClipped { from }) => m.blown.map(|a| (a, BlownSource::Preview { likely_clipped_from: Some(from.clone()) })),
        Some(RawBlown::Unavailable) | None => m.blown.map(|a| (a, BlownSource::Preview { likely_clipped_from: None })),
    }
}

/// Does the preview flag this frame (its blown grade under a clean 4)?
pub fn preview_flags(a: &BlownArea) -> bool {
    score_area(a).get() < 4.0
}

/// Exposure value at ISO 100 from a frame's camera facts: higher is less
/// light. `None` when the shutter, aperture or ISO is missing, or the facts make
/// no finite exposure (a shutter of 1/0, an infinite aperture).
pub fn ev100(f: &storylight_ingest::capture::ExifFacts) -> Option<f64> {
    let shutter = f.shutter.as_deref()?;
    let t = match shutter.split_once('/') {
        Some((a, b)) => a.trim().parse::<f64>().ok()? / b.trim().parse::<f64>().ok()?,
        None => shutter.trim().trim_end_matches('s').parse::<f64>().ok()?,
    };
    let n = f.aperture? as f64;
    let iso = f.iso?.max(1) as f64;
    (t > 0.0 && n > 0.0).then(|| (n * n / t).log2() - (iso / 100.0).log2()).filter(|ev| ev.is_finite())
}

/// One frame of a stack, as the plan sees it.
#[derive(Clone, Debug)]
pub struct PlanFrame {
    pub name: String,
    /// The preview's measure.
    pub jpeg: BlownArea,
    /// [`ev100`]; `None` keeps the frame to itself.
    pub ev: Option<f64>,
}

/// What to do about one frame of a stack that has no raw verdict of its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Check its raw. Tier 1 goes first: no sibling speaks for it. Tier 2 is a
    /// frame already inferred likely clipped.
    Check { tier: u8 },
    InferClean { from: String, clip: RawClip },
    InferClipped { from: String },
}

/// Whether `c` grades clean even with [`CLEAN_MARGIN`] times its blown area.
fn clean_with_margin(c: &RawClip) -> bool {
    let a = c.as_area();
    !preview_flags(&BlownArea { blown: a.blown * CLEAN_MARGIN, largest_blown: a.largest_blown * CLEAN_MARGIN, ..a })
}

/// Split a stack into runs at the same exposure ([`SAME_EXPOSURE_STOPS`]).
/// Frames without an exposure are each a run of their own.
fn exposure_runs(stack: &[PlanFrame]) -> Vec<Vec<usize>> {
    let mut known: Vec<usize> = (0..stack.len()).filter(|&i| stack[i].ev.is_some()).collect();
    known.sort_by(|&a, &b| stack[a].ev.partial_cmp(&stack[b].ev).unwrap_or(std::cmp::Ordering::Equal));
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut start = f64::NEG_INFINITY;
    for i in known {
        let ev = stack[i].ev.unwrap_or_default();
        match runs.last_mut() {
            Some(run) if ev - start <= SAME_EXPOSURE_STOPS + 1e-9 => run.push(i),
            _ => {
                start = ev;
                runs.push(vec![i]);
            }
        }
    }
    runs.extend((0..stack.len()).filter(|&i| stack[i].ev.is_none()).map(|i| vec![i]));
    runs
}

/// The step for each flagged frame of `stack` that has no raw verdict of its
/// own in `measured` (a frame's own count, or `None` when its raw can't be
/// counted). Frames the preview doesn't flag get no step: they are never
/// checked.
///
/// Within a run at the same exposure, a frame is inferred clean from a
/// measured sibling that is clean in the raw with a margin ([`CLEAN_MARGIN`])
/// and has at least as much blown in its preview (in total and in its largest
/// patch); inferred likely
/// clipped from a measured sibling clipped in the raw whose preview grade is
/// no more than [`SIMILAR_GRADE`] worse; and checked otherwise.
pub fn plan_stack(stack: &[PlanFrame], measured: &BTreeMap<String, Option<RawClip>>) -> Vec<(String, Step)> {
    let mut out = Vec::new();
    for run in exposure_runs(stack) {
        let sources: Vec<(&PlanFrame, RawClip)> =
            run.iter().filter_map(|&i| measured.get(&stack[i].name).copied().flatten().map(|c| (&stack[i], c))).collect();
        for &i in &run {
            let f = &stack[i];
            if measured.contains_key(&f.name) || !preview_flags(&f.jpeg) {
                continue;
            }
            let grade = score_area(&f.jpeg).get();
            let clean = sources
                .iter()
                .filter(|(s, c)| clean_with_margin(c) && s.jpeg.blown >= f.jpeg.blown && s.jpeg.largest_blown >= f.jpeg.largest_blown)
                .min_by(|a, b| a.0.jpeg.blown.partial_cmp(&b.0.jpeg.blown).unwrap_or(std::cmp::Ordering::Equal));
            let clipped = sources
                .iter()
                .filter(|(s, c)| preview_flags(&c.as_area()) && grade <= score_area(&s.jpeg).get() + SIMILAR_GRADE)
                .min_by(|a, b| {
                    let d = |s: &PlanFrame| (score_area(&s.jpeg).get() - grade).abs();
                    d(a.0).partial_cmp(&d(b.0)).unwrap_or(std::cmp::Ordering::Equal)
                });
            let step = match (clean, clipped) {
                (Some((s, c)), _) => Step::InferClean { from: s.name.clone(), clip: *c },
                (None, Some((s, _))) => Step::InferClipped { from: s.name.clone() },
                (None, None) => Step::Check { tier: 1 },
            };
            out.push((f.name.clone(), step));
        }
    }
    out
}

/// The frames to check next across `stacks`: in each run at the same exposure,
/// the frame worst in its preview among those no sibling speaks for (tier 1).
/// Only when no stack has one of those, the worst of the frames inferred likely
/// clipped (tier 2). Empty when nothing is left to check.
pub fn next_round(stacks: &[Vec<PlanFrame>], measured: &BTreeMap<String, Option<RawClip>>) -> Vec<String> {
    for tier in [1u8, 2] {
        let mut round = Vec::new();
        for stack in stacks {
            let steps: BTreeMap<String, Step> = plan_stack(stack, measured).into_iter().collect();
            for run in exposure_runs(stack) {
                let worst = run
                    .iter()
                    .map(|&i| &stack[i])
                    .filter(|f| match (steps.get(&f.name), tier) {
                        (Some(Step::Check { tier: 1 }), 1) => true,
                        (Some(Step::InferClipped { .. }), 2) => true,
                        _ => false,
                    })
                    .min_by(|a, b| score_area(&a.jpeg).get().partial_cmp(&score_area(&b.jpeg).get()).unwrap_or(std::cmp::Ordering::Equal));
                if let Some(f) = worst {
                    round.push(f.name.clone());
                }
            }
        }
        if !round.is_empty() {
            return round;
        }
    }
    Vec::new()
}

/// What a raw check of one collection did.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RawCheckReport {
    /// Frames whose raw was decoded and counted.
    pub checked: usize,
    /// Frames left inferred clean from a sibling.
    pub inferred_clean: usize,
    /// Frames still inferred likely clipped (none once the chore finishes).
    pub likely_clipped: usize,
    /// Frames the preview flagged, of those with a preview measure.
    pub flagged: usize,
}

/// Check the raws of the preview-flagged frames of the collection at `dir`,
/// stack by stack, and store what each frame is judged on.
///
/// `stacks` lists each stack's members by file name with their [`ev100`];
/// frames in no stack are each their own. Frames without a preview measure are
/// left for the standard chores. Lowest priority: it decodes one frame at a
/// time on its own lowest-priority thread ([`crate::raw_check_pool`]).
/// `progress` counts frames checked; `on_round` is called after each
/// round that decoded something, once its results are stored, with the names of the frames it checked.
pub fn raw_check_collection(
    dir: &str,
    stacks: &[Vec<(String, Option<f64>)>],
    progress: &std::sync::atomic::AtomicUsize,
    on_round: &(dyn Fn(&[String]) + Sync),
) -> RawCheckReport {
    raw_check_collection_with(dir, stacks, progress, on_round, &raw_clip_job)
}

/// Count the clipped photosites of the raw at `path` on the raw check's own
/// one-thread, lowest-priority pool: several raw decodes at once were slower in
/// total than one at a time (1.64 s each on one thread, 3.14 s on five,
/// 2026-08-30). What a work-queue job runs for a frame of the raw check.
pub fn raw_clip_job(path: &Path) -> Option<RawClip> {
    crate::raw_check_pool().install(|| crate::rawclip::raw_clip_of(&path.to_string_lossy()))
}

/// [`raw_check_collection`] with the counting of each frame's raw handed to
/// `clip_of`: the app sends each frame to its work queue as a job (so the lane
/// limits, the health trickle and the Tasks panel apply to it) and waits for the
/// answer; the plain version waits for other chores and counts on this thread's
/// own pool. `clip_of` is called one frame at a time, from the calling thread.
pub fn raw_check_collection_with(
    dir: &str,
    stacks: &[Vec<(String, Option<f64>)>],
    progress: &std::sync::atomic::AtomicUsize,
    on_round: &(dyn Fn(&[String]) + Sync),
    clip_of: &dyn Fn(&Path) -> Option<RawClip>,
) -> RawCheckReport {
    let root = PathBuf::from(dir);
    let path_of = |name: &str| root.join(name);
    let mut grouped: Vec<Vec<PlanFrame>> = Vec::new();
    let mut measured: BTreeMap<String, Option<RawClip>> = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut stack_of_names: Vec<Vec<(String, Option<f64>)>> = stacks.to_vec();
    // Frames in no stack, each alone.
    let in_stacks: std::collections::BTreeSet<String> = stacks.iter().flatten().map(|(n, _)| n.to_ascii_lowercase()).collect();
    for e in walkdir::WalkDir::new(&root).max_depth(1).into_iter().filter_map(|e| e.ok()) {
        if e.file_type().is_file() && crate::is_media(e.path()) {
            let name = e.file_name().to_string_lossy().into_owned();
            if !in_stacks.contains(&name.to_ascii_lowercase()) {
                stack_of_names.push(vec![(name, None)]);
            }
        }
    }
    let mut report = RawCheckReport::default();
    for stack in &stack_of_names {
        let mut frames = Vec::new();
        for (name, ev) in stack {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Some(m) = analysis::stored(&path_of(name)) else { continue };
            let Some(jpeg) = m.blown else { continue };
            report.flagged += preview_flags(&jpeg) as usize;
            match &m.raw_blown {
                // a count made under an older clip rule (an R5's, #1000) stays shown but is counted again: not "measured" for the plan
                Some(RawBlown::Measured { clip }) if !count_is_stale(&path_of(name), clip) => {
                    measured.insert(name.clone(), Some(*clip));
                }
                Some(RawBlown::Unavailable) => {
                    measured.insert(name.clone(), None);
                }
                _ => {}
            }
            frames.push(PlanFrame { name: name.clone(), jpeg, ev: *ev });
        }
        if !frames.is_empty() {
            grouped.push(frames);
        }
    }

    loop {
        // Record what is inferred now, so the view and the rank have it while
        // the checks go on.
        for stack in &grouped {
            for (name, step) in plan_stack(stack, &measured) {
                let verdict = match step {
                    Step::InferClean { from, clip } => Some(RawBlown::InferredClean { from, clip }),
                    Step::InferClipped { from } => Some(RawBlown::LikelyClipped { from }),
                    Step::Check { .. } => None,
                };
                analysis::put_raw_blown(&path_of(&name), verdict);
            }
        }
        let round = next_round(&grouped, &measured);
        if round.is_empty() {
            break;
        }
        // One frame at a time, from this thread.
        let mut results: Vec<(String, Option<RawClip>)> = Vec::new();
        for name in &round {
            let p = path_of(name);
            let clip = clip_of(&p);
            let verdict = match clip {
                Some(clip) => RawBlown::Measured { clip },
                None => RawBlown::Unavailable,
            };
            analysis::put_raw_blown(&p, Some(verdict));
            progress.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            results.push((name.clone(), clip));
        }
        report.checked += results.len();
        measured.extend(results);
        on_round(&round);
    }
    for stack in &grouped {
        for (_, step) in plan_stack(stack, &measured) {
            match step {
                Step::InferClean { .. } => report.inferred_clean += 1,
                Step::InferClipped { .. } => report.likely_clipped += 1,
                Step::Check { .. } => {}
            }
        }
    }
    report
}

/// Whether `path`'s record already has a verdict from its own raw (a count,
/// or that it has none), so counting it again would add nothing.
pub fn has_own_raw_count(path: &str) -> bool {
    analysis::stored(Path::new(path)).is_some_and(|m| match &m.raw_blown {
        Some(RawBlown::Measured { clip }) => !count_is_stale(Path::new(path), clip),
        Some(RawBlown::Unavailable) => true,
        _ => false,
    })
}

/// #1000: whether `clip`, a count stored for `path`, was made under an older clip rule than today's AND the file's body has a real top, so counting
/// it again gives a different answer. Only an R5's count from before the stamp is: every other body (the 5D III included) keeps its count. A stale
/// count stays what the frame is scored on until the new count replaces it (`put_raw_blown` lets an own count replace an own count and keeps it
/// against an inference); the raw check and Develop's decode count it again, in the place order of the chore, at the lowest priority.
pub(crate) fn count_is_stale(path: &Path, clip: &RawClip) -> bool {
    clip.rules < storylight_ingest::rawwhite::WHITE_RULES && body_has_real_top(path) == Some(true)
}

/// Whether the file's body has a real top, read from the file's header (milliseconds, no decode): `None` for a file that cannot be read (missing,
/// offline) or is no raw. Asked ONCE per file per session, whatever the answer: a file that cannot be read now keeps its old count and is not
/// asked again until the next session, so it is never re-queued over and over.
fn body_has_real_top(path: &Path) -> Option<bool> {
    static ASKED: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, Option<bool>>>> = std::sync::Mutex::new(None);
    if let Some(answer) = ASKED.lock().ok()?.get_or_insert_with(Default::default).get(path) {
        return *answer;
    }
    #[cfg(test)]
    tests::HEADER_READS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let answer = (|| {
        if !storylight_ingest::is_raw_path(path) {
            return None;
        }
        let src = rawler::rawsource::RawSource::new(path).ok()?;
        let decoder = rawler::get_decoder(&src).ok()?;
        let md = decoder.raw_metadata(&src, &Default::default()).ok()?;
        Some(storylight_ingest::rawwhite::has_real_top(&md.make, &md.model))
    })();
    ASKED.lock().ok()?.get_or_insert_with(Default::default).insert(path.to_path_buf(), answer);
    answer
}

/// Store `clip`, counted on `path`'s own sensor plane somewhere else (Develop
/// decodes the raw anyway), as the frame's raw measure. `false` when the file
/// can't be read.
pub fn store_raw_clip(path: &str, clip: RawClip) -> bool {
    analysis::put_raw_blown(Path::new(path), Some(RawBlown::Measured { clip }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many times `body_has_real_top` really read a header.
    pub(crate) static HEADER_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// #1000: a count made before the stamp is stale only where the body has a real top, a current one never is, and a file whose header cannot be read
    /// (missing or offline) keeps its old count, is asked about once in the session and is not re-queued over and over.
    #[test]
    fn an_unreadable_file_keeps_its_old_count_and_is_asked_once() {
        let gone = std::env::temp_dir().join(format!("sl-gone-{}.CR3", std::process::id()));
        let old = RawClip { all: 0.2, any: 0.3, ..Default::default() };
        assert_eq!(old.rules, 0, "a count with no stamp is rule 0");
        let before = HEADER_READS.load(std::sync::atomic::Ordering::SeqCst);
        assert!(!count_is_stale(&gone, &old), "a header that cannot be read: not stale, the old count stays");
        assert!(!count_is_stale(&gone, &old) && !count_is_stale(&gone, &old));
        assert_eq!(HEADER_READS.load(std::sync::atomic::Ordering::SeqCst) - before, 1, "asked once, not on every pass");
        let current = RawClip { rules: storylight_ingest::rawwhite::WHITE_RULES, ..old };
        assert!(!count_is_stale(&gone, &current), "a current count is never stale, and needs no header");
    }

    /// An old record without the stamp reads as rule 0.
    #[test]
    fn a_stored_count_without_a_stamp_reads_as_rule_zero() {
        let json = r#"{"source":"measured","clip":{"r":0.1,"g1":0.1,"g2":0.1,"b":0.1,"all":0.1,"any":0.1,"largest_all":0.1,"largest_any":0.1}}"#;
        let RawBlown::Measured { clip } = serde_json::from_str::<RawBlown>(json).unwrap() else { panic!("not measured") };
        assert_eq!(clip.rules, 0);
    }

    fn jpeg(blown: f32, largest: f32) -> BlownArea {
        BlownArea { blown, near_white: blown, largest_blown: largest, largest_near_white: largest }
    }
    fn frame(name: &str, blown: f32, largest: f32, ev: Option<f64>) -> PlanFrame {
        PlanFrame { name: name.into(), jpeg: jpeg(blown, largest), ev }
    }
    fn clip(all: f32, largest: f32) -> RawClip {
        RawClip { all, any: all, largest_all: largest, largest_any: largest, ..Default::default() }
    }
    const CLEAN: f32 = 0.0;
    const BAD: f32 = 0.2;

    #[test]
    fn the_worst_frame_of_a_stack_is_checked_first_and_a_clean_raw_clears_its_siblings() {
        let stack = vec![frame("a", 0.05, 0.01, Some(10.0)), frame("b", 0.20, 0.05, Some(10.0)), frame("c", 0.08, 0.02, Some(10.1))];
        let none = BTreeMap::new();
        assert_eq!(next_round(&[stack.clone()], &none), vec!["b".to_string()], "the worst preview goes first, alone");
        let measured: BTreeMap<_, _> = [("b".to_string(), Some(clip(CLEAN, CLEAN)))].into();
        let steps: BTreeMap<_, _> = plan_stack(&stack, &measured).into_iter().collect();
        assert_eq!(steps["a"], Step::InferClean { from: "b".into(), clip: clip(CLEAN, CLEAN) });
        assert_eq!(steps["c"], Step::InferClean { from: "b".into(), clip: clip(CLEAN, CLEAN) });
        assert!(next_round(&[stack], &measured).is_empty(), "nothing left to decode");
    }

    #[test]
    fn a_clipped_raw_marks_similar_siblings_likely_clipped_and_they_are_checked_later() {
        // b grades 0, a close to it, c far better (but still flagged).
        let stack = vec![frame("a", 0.15, 0.04, Some(10.0)), frame("b", 0.20, 0.05, Some(10.0)), frame("c", 0.021, 0.0026, Some(10.0))];
        let measured: BTreeMap<_, _> = [("b".to_string(), Some(clip(BAD, BAD)))].into();
        let steps: BTreeMap<_, _> = plan_stack(&stack, &measured).into_iter().collect();
        assert_eq!(steps["a"], Step::InferClipped { from: "b".into() });
        assert_eq!(steps["c"], Step::Check { tier: 1 }, "not similar: no inference");
        assert_eq!(next_round(&[stack.clone()], &measured), vec!["c".to_string()], "tier 1 before the likely clipped");
        let more: BTreeMap<_, _> = [("b".to_string(), Some(clip(BAD, BAD))), ("c".to_string(), None)].into();
        assert_eq!(next_round(&[stack], &more), vec!["a".to_string()], "then the likely clipped, at the lower tier");
    }

    #[test]
    fn a_bracket_is_not_inferred_across_exposures() {
        // A three-shot bracket, a stop apart: the darkest frame's clean raw
        // says nothing about the brighter ones.
        let stack = vec![frame("dark", 0.30, 0.10, Some(11.0)), frame("mid", 0.10, 0.03, Some(10.0)), frame("bright", 0.05, 0.02, Some(9.0))];
        let none = BTreeMap::new();
        let mut first = next_round(&[stack.clone()], &none);
        first.sort();
        assert_eq!(first, vec!["bright", "dark", "mid"], "each exposure is checked on its own");
        let measured: BTreeMap<_, _> = [("dark".to_string(), Some(clip(CLEAN, CLEAN)))].into();
        let steps: BTreeMap<_, _> = plan_stack(&stack, &measured).into_iter().collect();
        assert_eq!(steps["mid"], Step::Check { tier: 1 });
        assert_eq!(steps["bright"], Step::Check { tier: 1 });
    }

    /// The case from the Witchy shoot: a source only just clean in its raw
    /// does not clear a sibling; it is checked itself.
    #[test]
    fn a_source_barely_clean_in_the_raw_does_not_clear_its_siblings() {
        let stack = vec![frame("a", 0.05, 0.004, Some(7.97)), frame("b", 0.06, 0.01, Some(7.88))];
        let measured: BTreeMap<_, _> = [("b".to_string(), Some(clip(0.0097, 0.0017)))].into();
        assert!(!preview_flags(&clip(0.0097, 0.0017).as_area()), "b is clean in its raw");
        assert_eq!(plan_stack(&stack, &measured), vec![("a".to_string(), Step::Check { tier: 1 })]);
    }

    #[test]
    fn a_frame_without_an_exposure_is_never_inferred() {
        let stack = vec![frame("a", 0.05, 0.01, None), frame("b", 0.20, 0.05, None)];
        let measured: BTreeMap<_, _> = [("b".to_string(), Some(clip(CLEAN, CLEAN)))].into();
        assert_eq!(plan_stack(&stack, &measured), vec![("a".to_string(), Step::Check { tier: 1 })]);
    }

    #[test]
    fn a_frame_the_preview_shows_clean_is_never_checked() {
        let stack = vec![frame("clean", 0.001, 0.0005, Some(10.0)), frame("flagged", 0.2, 0.05, Some(10.0))];
        let none = BTreeMap::new();
        let steps = plan_stack(&stack, &none);
        assert_eq!(steps, vec![("flagged".to_string(), Step::Check { tier: 1 })]);
        let measured: BTreeMap<_, _> = [("flagged".to_string(), Some(clip(BAD, BAD)))].into();
        assert!(next_round(&[stack], &measured).is_empty());
    }

    #[test]
    fn a_sibling_with_a_bigger_patch_is_not_inferred_clean() {
        // b has more blown in total but a smaller largest patch than a.
        let stack = vec![frame("a", 0.03, 0.03, Some(10.0)), frame("b", 0.10, 0.01, Some(10.0))];
        let measured: BTreeMap<_, _> = [("b".to_string(), Some(clip(CLEAN, CLEAN)))].into();
        assert_eq!(plan_stack(&stack, &measured), vec![("a".to_string(), Step::Check { tier: 1 })]);
    }

    #[test]
    fn ev100_reads_the_stored_camera_facts() {
        let f = storylight_ingest::capture::ExifFacts { shutter: Some("1/125".into()), aperture: Some(2.8), iso: Some(100), ..Default::default() };
        assert!((ev100(&f).unwrap() - (2.8f64 * 2.8 * 125.0).log2()).abs() < 1e-6);
        let slow = storylight_ingest::capture::ExifFacts { shutter: Some("2s".into()), aperture: Some(8.0), iso: Some(400), ..Default::default() };
        assert!((ev100(&slow).unwrap() - ((64.0f64 / 2.0).log2() - 2.0)).abs() < 1e-6);
        assert_eq!(ev100(&storylight_ingest::capture::ExifFacts::default()), None);
    }

    /// A shutter written as a fraction over zero ("1/0", a camera that reports
    /// nothing) or an aperture of infinity is not an exposure: None, never +/-inf
    /// or NaN (it once reached bracket detection and panicked it, #527).
    #[test]
    fn ev100_is_none_when_the_camera_facts_make_no_exposure() {
        let facts = |shutter: &str, aperture: f32| storylight_ingest::capture::ExifFacts {
            shutter: Some(shutter.into()),
            aperture: Some(aperture),
            iso: Some(100),
            ..Default::default()
        };
        for (shutter, aperture, why) in [
            ("1/0", 2.8, "a shutter of 1/0 is infinite"),
            ("0/0", 2.8, "0/0 is not a number"),
            ("1/125", f32::INFINITY, "an infinite aperture"),
            ("1/125", f32::NAN, "a NaN aperture"),
            ("0", 2.8, "a zero shutter"),
        ] {
            assert_eq!(ev100(&facts(shutter, aperture)), None, "{why}");
        }
        assert!(ev100(&facts("1/125", 2.8)).is_some(), "a real exposure still reads");
    }

    fn measured_with(blown: Option<BlownArea>, raw: Option<RawBlown>) -> analysis::Measured {
        analysis::Measured { blown, raw_blown: raw, ..Default::default() }
    }

    #[test]
    fn the_raw_is_preferred_over_the_preview_and_says_so() {
        let preview = jpeg(0.3, 0.2);
        let (a, s) = blown_for_scoring(&measured_with(Some(preview), Some(RawBlown::Measured { clip: clip(0.01, 0.001) }))).unwrap();
        assert_eq!((a.blown, s), (0.01, BlownSource::Raw));
        let (a, s) = blown_for_scoring(&measured_with(Some(preview), None)).unwrap();
        assert_eq!((a, s), (preview, BlownSource::Preview { likely_clipped_from: None }));
        let (a, s) = blown_for_scoring(&measured_with(Some(preview), Some(RawBlown::Unavailable))).unwrap();
        assert_eq!((a, s), (preview, BlownSource::Preview { likely_clipped_from: None }), "no raw: the preview, no error");
    }

    #[test]
    fn the_blown_issue_and_the_rank_use_the_raw_and_the_issue_says_so() {
        let preview = jpeg(0.3, 0.2);
        let on_preview = measured_with(Some(preview), None);
        let clipped = measured_with(Some(preview), Some(RawBlown::Measured { clip: clip(0.12, 0.05) }));
        let clean = measured_with(Some(preview), Some(RawBlown::Measured { clip: clip(0.001, 0.0005) }));
        let blown_issue = |m: &analysis::Measured| crate::issues_of(m).into_iter().find(|i| i.kind == "blown");
        assert!(blown_issue(&on_preview).unwrap().detail.ends_with("measured on the camera preview"));
        let i = blown_issue(&clipped).unwrap();
        assert!(i.detail.starts_with("12.0% of the frame is blown") && i.detail.ends_with("measured on the raw"), "{}", i.detail);
        assert!(blown_issue(&clean).is_none(), "the raw has headroom: no issue");
        assert!(crate::rank_parts(&clean).1 > crate::rank_parts(&on_preview).1, "nor the exposure cap");
    }

    #[test]
    fn an_inferred_value_is_marked_inferred_with_its_source_frame() {
        let preview = jpeg(0.3, 0.2);
        let (_, s) = blown_for_scoring(&measured_with(Some(preview), Some(RawBlown::InferredClean { from: "_T1A0002.CR3".into(), clip: clip(0.0, 0.0) }))).unwrap();
        assert_eq!(s, BlownSource::RawInferred { from: "_T1A0002.CR3".into() });
        assert!(s.describe().contains("inferred from _T1A0002.CR3") && s.describe().contains("not measured"), "{}", s.describe());
        let (a, s) = blown_for_scoring(&measured_with(Some(preview), Some(RawBlown::LikelyClipped { from: "_T1A0002.CR3".into() }))).unwrap();
        assert_eq!(a, preview, "likely clipped is judged on its own preview, not a sibling's numbers");
        assert!(s.describe().contains("inferred from _T1A0002.CR3"));
    }

    /// The chore end to end on two JPEGs in one stack: the one the preview
    /// shows clean is never checked; the flagged one is, finds no raw, and
    /// stays judged on its preview, with no error.
    #[test]
    fn the_chore_checks_only_flagged_frames_and_a_file_without_a_raw_keeps_its_preview() {
        let clean = analysis::tests::frame("rawcheck-chore");
        let dir = clean.parent().unwrap().to_path_buf();
        let flagged = dir.join("flagged.jpg");
        image::RgbImage::from_fn(1200, 800, |x, y| if x < 600 && y < 400 { image::Rgb([255, 255, 255]) } else { image::Rgb([90, 90, 90]) })
            .save(&flagged)
            .unwrap();
        let want = analysis::Want { blown: true, ..Default::default() };
        assert!(!preview_flags(&analysis::measure(&clean, want).blown.unwrap()));
        assert!(preview_flags(&analysis::measure(&flagged, want).blown.unwrap()));

        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        let stack = vec![(name(&clean), Some(10.0)), (name(&flagged), Some(10.0))];
        let progress = std::sync::atomic::AtomicUsize::new(0);
        let rounds = std::sync::atomic::AtomicUsize::new(0);
        let report = raw_check_collection(&dir.to_string_lossy(), &[stack], &progress, &|_| {
            rounds.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        assert_eq!(rounds.into_inner(), 1);
        assert_eq!((report.flagged, report.checked), (1, 1), "{report:?}");

        let checked = crate::rawclip::tests::CHECKED.lock().unwrap().clone();
        let was_checked = |p: &Path| checked.iter().any(|c| Path::new(c) == p);
        assert!(!was_checked(&clean), "a frame the preview shows clean is never raw-checked");
        assert!(was_checked(&flagged));

        let m = analysis::stored(&flagged).unwrap();
        assert_eq!(m.raw_blown, Some(RawBlown::Unavailable));
        assert_eq!(blown_for_scoring(&m).unwrap().1, BlownSource::Preview { likely_clipped_from: None });
        assert!(analysis::stored(&clean).unwrap().raw_blown.is_none());
    }

    #[test]
    fn an_old_record_without_the_raw_field_still_reads() {
        let old = r#"{"v":1,"undecodable":false,"sharp":null,"stats":null,"tone":null,"blown":null,"subjects":null}"#;
        let m: analysis::Measured = serde_json::from_str(old).unwrap();
        assert!(m.raw_blown.is_none());
    }
}

//! Export quality (#1066, JW 332): the "High quality" choice on the Export screen, and the time an export is expected to take.
//!
//! "High quality" is ONE checkbox backed by a LIST of quality steps ([`STEPS`], JW 12-17: "I imagine we'll add a lot of little things to that
//! checkbox"). A step is a row: its id (what a receipt records), when it applies (a predicate on the photo and the size asked for), the clause
//! that says what it does, and what it adds to the time per megapixel. The checkbox is shown when at least one step applies to at least one photo
//! of the export; its help line joins the clauses of the steps that apply; the time is the base cost plus the extras of the steps that apply to
//! each photo. Adding a step later is one row and its test: no new UI. The choice is one bool, not a choice per step.
//!
//! Today there is one step: `full_size_draw`. An export of a raw up to [`crate::export::FIT_MAX`] on its long side takes the one pass off the
//! half-size working image (fast, but it leaves green and cyan fringes along edges, as the half-size demosaic does); with this step it is drawn
//! at full size with the RCD demosaic and shrunk (about five times slower, no fringes). Measured on a 45 MP R5 raw at 2048 px: 0.5 s and 2.5 s.
//!
//! The time model: seconds per megapixel of the source frame. Before any export has left receipts it is the measured starting values; after, it is
//! the median of what recent receipts of the same step set and size band took ([`Learned`]).

use crate::export::FIT_MAX;

/// What a step asks about one photo of the export.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Facts {
    /// The photo is a camera raw (a file that is demosaiced).
    pub raw: bool,
    /// The photo's longest side at full size, display-oriented, in pixels (None when the catalog has no size for it yet).
    pub frame_long: Option<u32>,
    /// Its size in megapixels (the fallback when the size is unknown, see [`crate::export_room::FALLBACK_DIMS`]).
    pub megapixels: f64,
}

/// One quality step.
pub struct Step {
    /// What a receipt records when the step ran: stable, never reused.
    pub id: &'static str,
    /// Does it apply to this photo at this long edge (`None` = the original's size)?
    pub applies: fn(&Facts, Option<u32>) -> bool,
    /// What it does, finishing "High quality: ". Lower case, no full stop.
    pub clause: &'static str,
    /// Seconds it adds per megapixel of the source frame, before any receipt has taught the model better.
    pub extra_s_per_mp: f64,
}

/// The cost of the plain export, seconds per megapixel of the source frame: 0.5 s for a 45 MP frame, measured (#1066).
pub const BASE_S_PER_MP: f64 = 0.5 / 45.0;

/// The id of the step that draws a small raw export at full size.
pub const FULL_SIZE_DRAW: &str = "full_size_draw";

/// The quality steps, in the order their clauses are read.
pub const STEPS: &[Step] = &[Step {
    id: FULL_SIZE_DRAW,
    applies: |f, long_edge| f.raw && long_edge.is_some_and(|le| le <= FIT_MAX && f.frame_long.is_none_or(|fl| le < fl)),
    clause: "removes colour fringes along edges",
    // 2.5 s a 45 MP frame with the step, 0.5 s without
    extra_s_per_mp: 2.0 / 45.0,
}];

/// The steps of `steps` that apply to at least one of `photos` at `long_edge`.
pub fn applicable<'a>(steps: &'a [Step], photos: &[Facts], long_edge: Option<u32>) -> Vec<&'a Step> {
    steps.iter().filter(|s| photos.iter().any(|p| (s.applies)(p, long_edge))).collect()
}

/// "High quality: A, B and C" for the steps that apply (without the time); None when none does.
pub fn help_clauses(steps: &[&Step]) -> Option<String> {
    let clauses: Vec<&str> = steps.iter().map(|s| s.clause).collect();
    let joined = match clauses.as_slice() {
        [] => return None,
        [one] => one.to_string(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    };
    Some(format!("High quality: {joined}"))
}

/// How long a time reads: "N seconds" under a minute, else "N minutes" (rounded up past the first, one is "1 minute").
pub fn about(seconds: f64) -> String {
    let s = seconds.max(0.0);
    if s < 60.0 {
        let n = (s.round() as u64).max(1);
        format!("about {n} second{}", if n == 1 { "" } else { "s" })
    } else {
        let n = (s / 60.0).round().max(1.0) as u64;
        format!("about {n} minute{}", if n == 1 { "" } else { "s" })
    }
}

/// The seconds an export of `photos` is expected to take at `long_edge` with the quality choice `on`: each photo's megapixels times the base cost
/// plus, when on, the extra of every step that applies to that photo. `rate` replaces the starting per-step values with what receipts have taught
/// (see [`Learned::rate`]); None uses the starting values.
pub fn seconds(steps: &[Step], photos: &[Facts], long_edge: Option<u32>, on: bool, rate: Option<&dyn Fn(&[&str]) -> Option<f64>>) -> f64 {
    photos
        .iter()
        .map(|p| {
            let ids: Vec<&str> = if on { steps.iter().filter(|s| (s.applies)(p, long_edge)).map(|s| s.id).collect() } else { Vec::new() };
            let per_mp = rate
                .and_then(|r| r(&ids))
                .unwrap_or_else(|| BASE_S_PER_MP + steps.iter().filter(|s| ids.contains(&s.id)).map(|s| s.extra_s_per_mp).sum::<f64>());
            p.megapixels * per_mp
        })
        .sum()
}

/// A size band of an export, the bands of #1001: a size up to the fit limit, a size over it but under the frame's own, and the frame's own (no size).
/// A receipt and the model use the same word for it.
pub fn band(long_edge: Option<u32>) -> &'static str {
    match long_edge {
        None => "original",
        Some(le) if le <= FIT_MAX => "fit",
        Some(_) => "tiled",
    }
}

/// One past export, as a receipt kept it: what ran and how long it took per megapixel of the source frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Past {
    /// The step ids that ran, sorted.
    pub steps: Vec<String>,
    pub band: String,
    pub seconds_per_mp: f64,
}

/// What recent receipts have taught the model: at least [`Learned::MIN`] past photos with the same steps and band, then the median of their cost.
pub struct Learned(pub Vec<Past>);

impl Learned {
    pub const MIN: usize = 5;

    /// The median seconds per megapixel of past exports of this step set and band, when there are enough of them.
    pub fn rate(&self, ids: &[&str], band: &str) -> Option<f64> {
        let mut want: Vec<&str> = ids.to_vec();
        want.sort_unstable();
        let mut v: Vec<f64> = self.0.iter().filter(|p| p.band == band && p.steps.iter().map(String::as_str).eq(want.iter().copied())).map(|p| p.seconds_per_mp).collect();
        if v.len() < Self::MIN {
            return None;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        Some(v[v.len() / 2])
    }
}

/// The facts about one photo the steps ask for: whether it is a raw, its size at full size (the catalog's, display-oriented) and its megapixels (a
/// frame the catalog has no size for yet counts as [`crate::export_room::FALLBACK_DIMS`]).
pub fn facts_of(cat: &storylight_catalog::Catalog, src: &str) -> Facts {
    let raw = crate::decodes_as_raw(std::path::Path::new(src));
    let dims = cat.dims_of(&[src.to_string()]).ok().and_then(|m| m.values().next().copied());
    let (w, h) = dims.unwrap_or(crate::export_room::FALLBACK_DIMS);
    Facts { raw, frame_long: dims.map(|(w, h)| w.max(h)), megapixels: w as f64 * h as f64 / 1e6 }
}

/// The ids of the steps that ran for one photo: those that apply to it when the person chose High quality, else none.
pub fn steps_run(steps: &[Step], on: bool, photo: &Facts, long_edge: Option<u32>) -> Vec<&'static str> {
    if !on {
        return Vec::new();
    }
    steps.iter().filter(|s| (s.applies)(photo, long_edge)).map(|s| s.id).collect()
}

impl Past {
    /// What a receipt teaches the model, when it says how big its photo was and how long it took.
    pub fn of(r: &storylight_catalog::receipts::ExportReceipt) -> Option<Past> {
        let (mp, ms) = (r.mp_milli as f64 / 1000.0, (r.render_ms as f64 + r.write_ms as f64) / 1000.0);
        if mp <= 0.0 || ms <= 0.0 {
            return None;
        }
        let mut steps: Vec<String> = r.steps.split(',').filter(|s| !s.is_empty()).map(str::to_string).collect();
        steps.sort();
        Some(Past { steps, band: band(r.long_edge).to_string(), seconds_per_mp: ms / mp })
    }
}

/// The answer of `photo.export.estimate` (#1066): does the choice apply to this export, the help line that says what it does and what it costs, and the
/// seconds the export is expected to take with the choice off and on. `on` is the person's choice now (it only counts where it applies).
pub fn estimate(steps: &[Step], photos: &[Facts], long_edge: Option<u32>, on: bool, learned: &Learned) -> serde_json::Value {
    let now = applicable(steps, photos, long_edge);
    let b = band(long_edge);
    let rate = |ids: &[&str]| learned.rate(ids, b);
    let rate: &dyn Fn(&[&str]) -> Option<f64> = &rate;
    let off = seconds(steps, photos, long_edge, false, Some(rate));
    let with = seconds(steps, photos, long_edge, true, Some(rate));
    let applies = !now.is_empty();
    let chosen = on && applies;
    let help = help_clauses(&now).map(|h| format!("{h}; adds {}", about((with - off).max(0.0))));
    serde_json::json!({
        "high_quality_applies": applies,
        "help": help,
        "seconds_off": off,
        "seconds_on": with,
        "seconds": if chosen { with } else { off },
        "estimate": about(if chosen { with } else { off }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(mp: f64, frame_long: Option<u32>) -> Facts {
        Facts { raw: true, frame_long, megapixels: mp }
    }
    fn jpeg(mp: f64) -> Facts {
        Facts { raw: false, frame_long: Some(6000), megapixels: mp }
    }

    /// JW 332: the checkbox is there ONLY when it applies: a raw exported smaller than full size by the fit path.
    #[test]
    fn the_step_applies_to_a_raw_at_a_size_under_the_frame_and_to_nothing_else() {
        let r = raw(45.0, Some(8192));
        for le in [Some(64), Some(1024), Some(2048), Some(FIT_MAX)] {
            assert_eq!(applicable(STEPS, &[r], le).len(), 1, "a raw at {le:?}");
        }
        assert!(applicable(STEPS, &[r], None).is_empty(), "the original size is drawn at full size already");
        assert!(applicable(STEPS, &[r], Some(FIT_MAX + 1)).is_empty() && applicable(STEPS, &[r], Some(6000)).is_empty(), "a size over the fit limit takes the tiles already");
        assert!(applicable(STEPS, &[jpeg(24.0)], Some(2048)).is_empty(), "a JPEG has no demosaic to improve");
        assert!(applicable(STEPS, &[raw(12.0, Some(2000))], Some(2048)).is_empty(), "a size at or over the frame's own is never an enlargement");
        assert_eq!(applicable(STEPS, &[jpeg(24.0), r], Some(2048)).len(), 1, "one raw among JPEGs is enough");
        assert_eq!(applicable(STEPS, &[raw(45.0, None)], Some(2048)).len(), 1, "an unknown frame size does not hide it");
    }

    /// The help line and the time come from the LIST: a second, test-only row joins the line and adds its time (JW 12-17, Tech Lead 4549).
    #[test]
    fn the_help_line_and_the_time_come_from_the_step_list() {
        let second = Step { id: "test_only", applies: |f, _| f.raw, clause: "evens out the noise", extra_s_per_mp: 1.0 / 45.0 };
        let both = [Step { id: STEPS[0].id, applies: STEPS[0].applies, clause: STEPS[0].clause, extra_s_per_mp: STEPS[0].extra_s_per_mp }, second];
        let photos = [raw(45.0, Some(8192))];
        let now = applicable(&both, &photos, Some(2048));
        assert_eq!(help_clauses(&now).as_deref(), Some("High quality: removes colour fringes along edges and evens out the noise"));
        let one = applicable(STEPS, &photos, Some(2048));
        assert_eq!(help_clauses(&one).as_deref(), Some("High quality: removes colour fringes along edges"));
        assert!(help_clauses(&applicable(STEPS, &[jpeg(10.0)], Some(2048))).is_none(), "no step, no line");
        let (off, on1, on2) = (seconds(&both, &photos, Some(2048), false, None), seconds(STEPS, &photos, Some(2048), true, None), seconds(&both, &photos, Some(2048), true, None));
        assert!((off - 0.5).abs() < 1e-9, "the plain export of a 45 MP raw: {off}");
        assert!((on1 - 2.5).abs() < 1e-9, "with the one step: {on1}");
        assert!((on2 - 3.5).abs() < 1e-9, "the second row's time adds: {on2}");
        let three = [Step { id: "a", applies: |_, _| true, clause: "A", extra_s_per_mp: 0.0 }, Step { id: "b", applies: |_, _| true, clause: "B", extra_s_per_mp: 0.0 }, Step { id: "c", applies: |_, _| true, clause: "C", extra_s_per_mp: 0.0 }];
        assert_eq!(help_clauses(&applicable(&three, &photos, None)).as_deref(), Some("High quality: A, B and C"));
    }

    /// The time is per photo: only the raws that the step applies to pay for it.
    #[test]
    fn only_the_photos_a_step_applies_to_pay_for_it() {
        let photos = [raw(45.0, Some(8192)), jpeg(45.0)];
        let on = seconds(STEPS, &photos, Some(2048), true, None);
        assert!((on - (2.5 + 0.5)).abs() < 1e-9, "the raw pays 2.5 s, the JPEG 0.5 s: {on}");
    }

    #[test]
    fn a_time_reads_in_seconds_under_a_minute_and_minutes_after() {
        assert_eq!(about(0.2), "about 1 second");
        assert_eq!(about(30.0), "about 30 seconds");
        assert_eq!(about(59.4), "about 59 seconds");
        assert_eq!(about(60.0), "about 1 minute");
        assert_eq!(about(150.0), "about 3 minutes");
        assert_eq!(about(3600.0), "about 60 minutes");
    }

    /// Before any receipt the estimate uses the starting values; after enough of them it follows what they say (the median, for this step set and band).
    #[test]
    fn the_estimate_starts_from_the_measured_values_and_follows_receipts() {
        let photos = [raw(45.0, Some(8192)); 10];
        let start = seconds(STEPS, &photos, Some(2048), true, None);
        assert!((start - 25.0).abs() < 1e-9, "10 photos x 2.5 s: {start}");
        let past = |steps: &[&str], band: &str, s: f64| Past { steps: steps.iter().map(|s| s.to_string()).collect(), band: band.into(), seconds_per_mp: s };
        // 4 receipts are not enough
        let few = Learned((0..4).map(|_| past(&[FULL_SIZE_DRAW], "fit", 0.2)).collect());
        assert_eq!(few.rate(&[FULL_SIZE_DRAW], "fit"), None);
        // 5 of this set and band, plus others that must not count (another band, another step set, an outlier)
        let mut v: Vec<Past> = [0.10, 0.11, 0.12, 0.13, 0.90].iter().map(|s| past(&[FULL_SIZE_DRAW], "fit", *s)).collect();
        v.push(past(&[FULL_SIZE_DRAW], "tiled", 5.0));
        v.push(past(&[], "fit", 5.0));
        let learned = Learned(v);
        assert_eq!(learned.rate(&[FULL_SIZE_DRAW], "fit"), Some(0.12), "the median of the five, an outlier not counted");
        let rate = |ids: &[&str]| learned.rate(ids, "fit");
        let rate: &dyn Fn(&[&str]) -> Option<f64> = &rate;
        let after = seconds(STEPS, &photos, Some(2048), true, Some(rate));
        assert!((after - 10.0 * 45.0 * 0.12).abs() < 1e-9, "follows the receipts: {after}");
        // a step set with no history falls back to the starting values
        let off = seconds(STEPS, &photos, Some(2048), false, Some(rate));
        assert!((off - 5.0).abs() < 1e-9, "no history for the plain export: the starting 0.5 s each: {off}");
    }

    /// A receipt says what ran: the steps that apply, only with High quality on; and a past receipt teaches the model what it took per megapixel.
    #[test]
    fn a_receipt_records_the_steps_that_ran_and_teaches_the_model_its_cost() {
        let r = raw(45.0, Some(8192));
        assert_eq!(steps_run(STEPS, true, &r, Some(2048)), [FULL_SIZE_DRAW]);
        assert!(steps_run(STEPS, false, &r, Some(2048)).is_empty(), "off: none ran");
        assert!(steps_run(STEPS, true, &r, Some(6000)).is_empty(), "on, but it does not apply at 6000 px: none ran");
        assert!(steps_run(STEPS, true, &jpeg(10.0), Some(2048)).is_empty(), "on, a JPEG: none ran");
        let rec = storylight_catalog::receipts::ExportReceipt { long_edge: Some(2048), mp_milli: 45_000, steps: FULL_SIZE_DRAW.into(), render_ms: 2400, write_ms: 100, ..Default::default() };
        let p = Past::of(&rec).expect("a receipt with a size and a time");
        assert_eq!((p.steps.as_slice(), p.band.as_str()), (&[FULL_SIZE_DRAW.to_string()][..], "fit"));
        assert!((p.seconds_per_mp - 2.5 / 45.0).abs() < 1e-9, "{}", p.seconds_per_mp);
        assert!(Past::of(&storylight_catalog::receipts::ExportReceipt::default()).is_none(), "an old row with no size teaches nothing");
    }

    /// The estimate answer: hidden when no step applies; the help line carries the clause and the extra time; it follows receipts once there are enough.
    #[test]
    fn the_estimate_answer_says_whether_the_choice_applies_and_what_it_costs() {
        let none = Learned(Vec::new());
        let raws = [raw(45.0, Some(8192)); 20];
        let a = estimate(STEPS, &raws, Some(2048), true, &none);
        assert_eq!(a["high_quality_applies"], true);
        assert_eq!(a["help"], "High quality: removes colour fringes along edges; adds about 40 seconds");
        assert_eq!(a["estimate"], "about 50 seconds", "20 x 2.5 s = 50 s, on");
        assert_eq!(estimate(STEPS, &raws, Some(2048), false, &none)["estimate"], "about 10 seconds", "20 x 0.5 s, off");
        let b = estimate(STEPS, &[jpeg(24.0)], Some(2048), true, &none);
        assert_eq!(b["high_quality_applies"], false);
        assert!(b["help"].is_null());
        assert_eq!(b["seconds"], b["seconds_off"], "a choice that does not apply costs nothing");
        // receipts: 5 of this set at 0.2 s/MP make the 20 raws 180 s
        let taught = Learned((0..5).map(|_| Past { steps: vec![FULL_SIZE_DRAW.into()], band: "fit".into(), seconds_per_mp: 0.2 }).collect());
        let c = estimate(STEPS, &raws, Some(2048), true, &taught);
        assert_eq!(c["estimate"], "about 3 minutes");
    }

    #[test]
    fn the_bands_are_the_ones_of_the_export_table() {
        assert_eq!((band(None), band(Some(1024)), band(Some(FIT_MAX)), band(Some(FIT_MAX + 1))), ("original", "fit", "fit", "tiled"));
    }
}

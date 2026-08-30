//! Everything Storylight measures about one frame, gathered in one place and
//! laid out as a report.
//!
//! [`photo_report`] gathers a frame's [`FrameFacts`] once (the stored
//! measurements, the rank sub-scores, the issues, the derived tags) and hands
//! them to a list of section presenters. Each one decides whether it applies to
//! this frame and, if so, turns the facts into a [`Section`] of rows
//! `name | value (unit) | grade`. The Analysis view draws the report without
//! knowing any section, so a new section or row is a change here only.
//!
//! The report shows every number we produce, graded or not. A grade is on the
//! 0 (worst) to 4 (best) scale of the rest of the app, and is `None` for a value
//! nothing grades; the view shows a dash. A value that could not be measured is
//! also `None` (a frame that won't decode has a report full of dashes, not an
//! error).
//!
//! Every grade comes from a rubric (`crate::rubric`); the presenter only picks
//! which rubric scores which value.
//!
//! Not built, so not shown: by-zone light, "percentage sharp" (waits on the
//! focus map, TODO #164), subject sections (person, building: they wait on an
//! object detector; [`FrameFacts::subjects`] is empty until one exists).

use std::path::Path;

use serde::Serialize;

use crate::analysis::{self, Measured, Want};
use crate::blown::BlownArea;
use crate::rubric::blown::{BlownShare, LargestBlownRegion};
use crate::rubric::sharpness::SharpnessBuckets;
use crate::rubric::{AlreadyScored, Quantity, Rubric, Score, SubScoreRubric};
use crate::Issue;

/// What the view draws.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub path: String,
    /// Why most rows are dashes, when they are ("the preview could not be
    /// decoded"); `None` when the frame measured normally.
    pub status: Option<String>,
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Section {
    pub id: String,
    pub title: String,
    /// Rows directly under the title.
    pub rows: Vec<Row>,
    /// Groups within the section (Light has overall, blown out, crushed).
    pub subsections: Vec<Section>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub value: Option<Value>,
    pub unit: Option<String>,
    /// 0 (worst) .. 4 (best), or `None` when nothing grades this value.
    pub grade: Option<f32>,
    /// What it measures and how, for a tooltip.
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Value {
    Num(f64),
    Text(String),
}

/// One frame's facts, gathered once and read by every section.
pub(crate) struct FrameFacts {
    pub measured: Measured,
    /// Rank sub-scores, each 0..1: sharp, exposure, contrast, colour. `None`
    /// when nothing about the frame could be measured.
    pub sub: Option<(f32, f32, f32, f32)>,
    /// The combined best-of-stack rank, 0..4.
    pub rank: Option<f32>,
    /// What `frame_issues` finds; the acceptability score is the lowest of
    /// them, or 4.0 for none. `None` when sharpness is unmeasured.
    pub issues: Option<Vec<Issue>>,
    /// The develop tags derived from the stats ("warm-cast", "flat" ...).
    pub tags: Vec<String>,
    /// What an object detector found ("person", "building"). Empty until one
    /// exists. Only a test's section reads it today; a subject section's
    /// `applies` will.
    #[allow(dead_code)]
    pub subjects: Vec<String>,
    /// What the catalog holds about the frame.
    pub stored: Stored,
    /// The camera-fact tags derived from the stored EXIF ("wide", "low-light").
    pub camera_tags: Vec<String>,
}

/// The catalog's side of a frame, which the library crate doesn't read itself:
/// the caller (the app) fills it from the catalog row. All empty is a frame the
/// catalog has no row for.
#[derive(Clone, Debug, Default)]
pub struct Stored {
    /// 1 pick, -1 reject, 0 none.
    pub flag: i8,
    /// The colour label's name.
    pub label: Option<String>,
    /// EXIF capture time, unix seconds.
    pub captured_at: Option<i64>,
    pub exif: Option<storylight_ingest::capture::ExifFacts>,
    /// Why the decoder refused the file, when it did.
    pub decode_error: Option<String>,
}

impl FrameFacts {
    pub(crate) fn from_measured(m: Measured, stored: Stored) -> FrameFacts {
        let any = m.sharp.is_some() || m.tone.is_some();
        let parts = crate::rank_parts(&m);
        FrameFacts {
            camera_tags: stored.exif.as_ref().map(storylight_ingest::capture::tags_from_exif).unwrap_or_default(),
            stored,
            sub: any.then_some((parts.0, parts.1, parts.2, parts.3)),
            rank: any.then_some(parts.4),
            issues: (m.sharp.is_some() || m.blown.is_some()).then(|| crate::issues_of(&m)),
            tags: m.stats.as_ref().map(crate::tags_from_stats).unwrap_or_default(),
            subjects: Vec::new(),
            measured: m,
        }
    }

    /// Decode (at most once) and read everything about `path`.
    pub(crate) fn gather(path: &Path, stored: Stored) -> FrameFacts {
        let want = Want { sharp: true, stats: true, tone: true, blown: true, subjects: true };
        FrameFacts::from_measured(analysis::measure(path, want), stored)
    }
}

/// One section of the report. To add a section, implement this and list it in
/// [`presenters`].
pub(crate) trait SectionPresenter {
    fn id(&self) -> &'static str;
    fn title(&self) -> &'static str;
    /// Whether this frame has anything for the section (a person section
    /// applies only to a frame with a person in it).
    fn applies(&self, facts: &FrameFacts) -> bool;
    /// The section's rows and subsections; [`build_report`] puts the
    /// presenter's own id and title on top.
    fn present(&self, facts: &FrameFacts) -> Body;
}

/// What a presenter fills in: the section's own rows and its subsections.
pub(crate) struct Body {
    pub rows: Vec<Row>,
    pub subsections: Vec<Section>,
}

fn body(rows: Vec<Row>, subsections: Vec<Section>) -> Body {
    Body { rows, subsections }
}

/// The sections, in the order they are shown.
pub(crate) fn presenters() -> Vec<Box<dyn SectionPresenter>> {
    vec![Box::new(Light), Box::new(Detail), Box::new(Colour), Box::new(Shot), Box::new(Library), Box::new(QualitySummary)]
}

pub(crate) fn build_report(path: &str, facts: &FrameFacts, presenters: &[Box<dyn SectionPresenter>]) -> Report {
    let status = match (&facts.stored.decode_error, facts.measured.undecodable) {
        (Some(e), _) => Some(format!("The decoder refused this file ({e}), so nothing could be measured.")),
        (None, true) => Some("The camera's preview in this file could not be decoded, so nothing could be measured.".to_string()),
        _ => None,
    };
    Report {
        path: path.to_string(),
        status,
        sections: presenters
            .iter()
            .filter(|p| p.applies(facts))
            .map(|p| {
                let b = p.present(facts);
                section(p.id(), p.title(), b.rows, b.subsections)
            })
            .collect(),
    }
}

impl Report {
    /// The report as plain text, for a caller that reads text (the MCP tool).
    /// One line per row: `name: value unit  (grade g)`, a dash for no grade.
    pub fn to_text(&self) -> String {
        fn put(s: &Section, depth: usize, out: &mut String) {
            let pad = "  ".repeat(depth);
            out.push_str(&format!("{pad}{}\n", s.title));
            for r in &s.rows {
                let value = match &r.value {
                    Some(Value::Num(n)) => format!("{n}"),
                    Some(Value::Text(t)) => t.clone(),
                    None => "-".into(),
                };
                let unit = match (&r.value, &r.unit) {
                    (Some(Value::Num(_)), Some(u)) => format!(" {u}"),
                    _ => String::new(),
                };
                let grade = r.grade.map(|g| format!("{g:.1}")).unwrap_or_else(|| "-".into());
                out.push_str(&format!("{pad}  {}: {value}{unit}  (grade {grade})\n", r.name));
            }
            for sub in &s.subsections {
                put(sub, depth + 1, out);
            }
        }
        let mut out = String::new();
        if let Some(st) = &self.status {
            out.push_str(&format!("{st}\n"));
        }
        for s in &self.sections {
            put(s, 0, &mut out);
        }
        out
    }
}

/// The report for one frame. Decodes the frame's preview only if a measurement
/// is missing from its stored record (once), so call it off the window thread.
pub fn photo_report(path: &str, stored: Stored) -> Report {
    let facts = FrameFacts::gather(Path::new(path), stored);
    build_report(path, &facts, &presenters())
}

// ---------------------------------------------------------------- row helpers

const PREVIEW: &str = "Measured on the camera's embedded preview, not the raw.";

fn row(id: &str, name: &str, value: Option<f64>, unit: &str, grade: Option<f32>, note: &str) -> Row {
    Row {
        id: id.into(),
        name: name.into(),
        value: value.map(Value::Num),
        unit: (!unit.is_empty()).then(|| unit.to_string()),
        grade,
        note: (!note.is_empty()).then(|| note.to_string()),
    }
}

fn text_row(id: &str, name: &str, value: Option<String>, grade: Option<f32>, note: &str) -> Row {
    Row {
        id: id.into(),
        name: name.into(),
        value: value.map(Value::Text),
        unit: None,
        grade,
        note: (!note.is_empty()).then(|| note.to_string()),
    }
}

fn pct(f: Option<f32>) -> Option<f64> {
    f.map(|f| (f as f64 * 1000.0).round() / 10.0)
}

fn round(v: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (v * k).round() / k
}

/// A row's grade: what `rubric` scores the value, `None` when there is no value.
/// Every grade in the report comes through here.
fn graded<R: Rubric>(rubric: &R, value: Option<f64>) -> Option<f32> {
    rubric.score(Quantity::new(value?, rubric.unit())).map(Score::get)
}

fn section(id: &str, title: &str, rows: Vec<Row>, subsections: Vec<Section>) -> Section {
    Section { id: id.into(), title: title.into(), rows, subsections }
}

// ------------------------------------------------------------------- sections

struct Light;

impl SectionPresenter for Light {
    fn id(&self) -> &'static str {
        "light"
    }
    fn title(&self) -> &'static str {
        "Light"
    }
    fn applies(&self, _: &FrameFacts) -> bool {
        true
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let s = f.measured.stats.as_ref();
        let b: Option<&BlownArea> = f.measured.blown.as_ref();
        let exposure = f.sub.map(|p| p.1);
        let contrast = f.sub.map(|p| p.2);

        let overall = section(
            "light-overall",
            "Overall light",
            vec![
                row("luma_mean", "Mean brightness", s.map(|s| round(s.luma_mean as f64, 1)), "of 255", None, PREVIEW),
                row("luma_std", "Contrast (spread of brightness)", s.map(|s| round(s.luma_std as f64, 1)), "of 255", None, PREVIEW),
                row(
                    "exposure_score",
                    "Exposure score",
                    exposure.map(|e| round(e as f64, 2)),
                    "0-1",
                    graded(&SubScoreRubric, exposure.map(f64::from)),
                    "The rank's exposure sub-score: penalises clipping and a mean far from midtone. Measured on the 320 px thumbnail of the embedded preview.",
                ),
                row(
                    "contrast_score",
                    "Contrast score",
                    contrast.map(|c| round(c as f64, 2)),
                    "0-1",
                    graded(&SubScoreRubric, contrast.map(f64::from)),
                    "The rank's contrast sub-score: the 5th to 95th percentile brightness spread.",
                ),
            ],
            vec![],
        );

        let blown = section(
            "light-blown",
            "Blown out",
            vec![
                row(
                    "blown_largest",
                    "Largest blown region",
                    pct(b.map(|b| b.largest_blown)),
                    "% of frame",
                    graded(&LargestBlownRegion, b.map(|b| b.largest_blown as f64)),
                    "The biggest connected patch of pure white (brightness 251 or more), on a 512 px copy of the camera's embedded preview, not the raw. One large patch counts more than the same area as scattered sparkle.",
                ),
                row(
                    "blown",
                    "Blown pixels",
                    pct(b.map(|b| b.blown)),
                    "% of frame",
                    graded(&BlownShare, b.map(|b| b.blown as f64)),
                    "Pixels at pure white (brightness 251 or more), the same line the blown-highlights tag uses (which needs 5% of the frame). Camera's embedded preview, not the raw.",
                ),
                row(
                    "near_white_largest",
                    "Largest near-white region",
                    pct(b.map(|b| b.largest_near_white)),
                    "% of frame",
                    None,
                    "The biggest connected patch at brightness 235 or more: a looser band, so a patch just under the clip shows. Camera's embedded preview, not the raw.",
                ),
                row(
                    "near_white",
                    "Near-white pixels",
                    pct(b.map(|b| b.near_white)),
                    "% of frame",
                    None,
                    "Pixels at brightness 235 or more. Camera's embedded preview, not the raw.",
                ),
                row("bright_frac", "Bright area", pct(s.map(|s| s.bright_frac)), "% of frame", None, "Pixels above three-quarter brightness (high-key sense). Camera's embedded preview."),
            ],
            vec![],
        );

        let crushed = section(
            "light-crushed",
            "Crushed and dark",
            vec![
                row("clip_low", "Crushed pixels", pct(s.map(|s| s.clip_low)), "% of frame", None, "Pixels at black (brightness 4 or less), the opposite of blown. Camera's embedded preview."),
                row("dark_frac", "Dark area", pct(s.map(|s| s.dark_frac)), "% of frame", None, "Pixels below quarter brightness (low-key sense). Camera's embedded preview."),
            ],
            vec![],
        );

        body(vec![], vec![overall, blown, crushed])
    }
}

struct Detail;

impl SectionPresenter for Detail {
    fn id(&self) -> &'static str {
        "detail"
    }
    fn title(&self) -> &'static str {
        "Detail"
    }
    fn applies(&self, _: &FrameFacts) -> bool {
        true
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let sh = f.measured.sharp;
        let sub = f.sub.map(|p| p.0);
        body(
            vec![
                row(
                    "sharp_best",
                    "Sharpest region",
                    sh.map(|s| round(s.best_region, 1)),
                    "variance of Laplacian",
                    graded(&SharpnessBuckets, sh.map(|s| s.best_region)),
                    "The second-sharpest tile of a 6 by 4 grid on the 1000 px preview: the in-focus part. Graded in whole steps against frames JW labelled.",
                ),
                row("sharp_overall", "Whole-frame sharpness", sh.map(|s| round(s.overall, 1)), "variance of Laplacian", None, "The same measure over the whole frame."),
                row(
                    "sharp_score",
                    "Sharpness score",
                    sub.map(|s| round(s as f64, 2)),
                    "0-1",
                    graded(&SubScoreRubric, sub.map(f64::from)),
                    "The rank's continuous sharpness sub-score (a log ramp over the sharpest region).",
                ),
            ],
            vec![],
        )
    }
}

struct Colour;

impl SectionPresenter for Colour {
    fn id(&self) -> &'static str {
        "colour"
    }
    fn title(&self) -> &'static str {
        "Colour"
    }
    fn applies(&self, _: &FrameFacts) -> bool {
        true
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let s = f.measured.stats.as_ref();
        let colour = f.sub.map(|p| p.3);
        let cast = s.map(|_| {
            if f.tags.iter().any(|t| t == "warm-cast") {
                "warm"
            } else if f.tags.iter().any(|t| t == "cool-cast") {
                "cool"
            } else {
                "neutral"
            }
            .to_string()
        });
        body(
            vec![
                row("chroma", "Saturation", pct(s.map(|s| s.chroma_mean)), "% mean", None, "Mean saturation across the frame. Camera's embedded preview."),
                row("r_mean", "Mean red", s.map(|s| round(s.r_mean as f64, 1)), "of 255", None, PREVIEW),
                row("g_mean", "Mean green", s.map(|s| round(s.g_mean as f64, 1)), "of 255", None, PREVIEW),
                row("b_mean", "Mean blue", s.map(|s| round(s.b_mean as f64, 1)), "of 255", None, PREVIEW),
                text_row("cast", "Colour cast", cast, None, "Warm or cool when mean red and blue differ by more than 25 of 255."),
                row(
                    "colour_score",
                    "Colour score",
                    colour.map(|c| round(c as f64, 2)),
                    "0-1",
                    graded(&SubScoreRubric, colour.map(f64::from)),
                    "The rank's colourfulness sub-score (Hasler-Susstrunk). A mild reward with a low weight.",
                ),
            ],
            vec![],
        )
    }
}

/// How the shot was taken: the camera facts read from the file's header at
/// index time (no pixels). Shown for every frame; a JPEG, or a frame the index
/// pass hasn't reached, has dashes.
struct Shot;

impl SectionPresenter for Shot {
    fn id(&self) -> &'static str {
        "shot"
    }
    fn title(&self) -> &'static str {
        "Shot"
    }
    fn applies(&self, _: &FrameFacts) -> bool {
        true
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let e = f.stored.exif.as_ref();
        let note = "Read from the file's header when the collection was indexed.";
        let camera = e.and_then(|e| match (e.make.as_deref(), e.model.as_deref()) {
            (Some(mk), Some(md)) if md.starts_with(mk) => Some(md.to_string()),
            (Some(mk), Some(md)) => Some(format!("{mk} {md}")),
            (None, Some(md)) => Some(md.to_string()),
            (Some(mk), None) => Some(mk.to_string()),
            _ => None,
        });
        let dims = e.and_then(|e| e.width.zip(e.height));
        let orientation = dims.map(|(w, h)| if h > w { "portrait" } else { "landscape" }.to_string());
        let captured = f.stored.captured_at.and_then(|s| {
            use chrono::TimeZone;
            chrono::Local.timestamp_opt(s, 0).single().map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        });
        body(
            vec![
                text_row("camera", "Camera", camera, None, note),
                text_row("lens", "Lens", e.and_then(|e| e.lens.clone()), None, note),
                text_row("serial", "Body serial", e.and_then(|e| e.serial.clone()), None, note),
                row("focal", "Focal length", e.and_then(|e| e.focal_mm).map(|v| round(v as f64, 1)), "mm", None, note),
                row("aperture", "Aperture", e.and_then(|e| e.aperture).map(|v| round(v as f64, 1)), "f-number", None, note),
                text_row("shutter", "Shutter", e.and_then(|e| e.shutter.clone()), None, note),
                row("iso", "ISO", e.and_then(|e| e.iso).map(|v| v as f64), "ISO", None, note),
                text_row("size", "Size", dims.map(|(w, h)| format!("{w} x {h} px")), None, "Display-oriented pixel dimensions of the raw."),
                row("megapixels", "Megapixels", dims.map(|(w, h)| round(w as f64 * h as f64 / 1e6, 1)), "MP", None, "Width times height."),
                text_row("orientation", "Orientation", orientation, None, "Portrait when taller than wide."),
                text_row("captured", "Captured", captured, None, "EXIF capture time, local."),
                text_row(
                    "camera_tags",
                    "Camera-fact tags",
                    e.map(|_| if f.camera_tags.is_empty() { "none".to_string() } else { f.camera_tags.join(", ") }),
                    None,
                    "Derived from the stored camera facts: wide/tall, wide-angle/telephoto, low-light, long-exposure/action, daylight/night.",
                ),
            ],
            vec![],
        )
    }
}

/// What the library holds about the frame: the user's own marks.
struct Library;

impl SectionPresenter for Library {
    fn id(&self) -> &'static str {
        "library"
    }
    fn title(&self) -> &'static str {
        "In your library"
    }
    fn applies(&self, _: &FrameFacts) -> bool {
        true
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let flag = match f.stored.flag {
            1 => "pick",
            -1 => "reject",
            _ => "unflagged",
        };
        body(
            vec![
                text_row("flag", "Flag", Some(flag.to_string()), None, "Your pick or reject."),
                text_row("label", "Colour label", Some(f.stored.label.clone().unwrap_or_else(|| "none".into())), None, "The name of the colour label."),
                text_row(
                    "decode_error",
                    "Decode error",
                    Some(f.stored.decode_error.clone().unwrap_or_else(|| "none".into())),
                    None,
                    "Why the decoder refused the file, when it did.",
                ),
            ],
            vec![],
        )
    }
}

struct QualitySummary;

impl SectionPresenter for QualitySummary {
    fn id(&self) -> &'static str {
        "quality"
    }
    fn title(&self) -> &'static str {
        "Quality summary"
    }
    fn applies(&self, _: &FrameFacts) -> bool {
        true
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let accept = f.issues.as_ref().map(|i| i.iter().map(|i| i.score).fold(4.0_f32, f32::min));
        let mut rows = vec![
            row("rank", "Rank score", f.rank.map(|r| round(r as f64, 2)), "0-4", graded(&AlreadyScored, f.rank.map(f64::from)), "The weighted best-of-stack score that orders a burst."),
            row(
                "acceptability",
                "Acceptability",
                accept.map(|a| round(a as f64, 2)),
                "0-4",
                graded(&AlreadyScored, accept.map(f64::from)),
                "The weakest link: the lowest issue score, or 4 when no issue is found. Softness and blown area are the issues today; a frame whose blown area is not measured yet is not penalised for it.",
            ),
        ];
        for i in f.issues.iter().flatten() {
            rows.push(text_row(&format!("issue_{}", i.kind), &format!("Issue: {}", i.kind), Some(i.detail.clone()), graded(&AlreadyScored, Some(i.score as f64)), ""));
        }
        let tags = f.measured.stats.as_ref().map(|_| if f.tags.is_empty() { "none".to_string() } else { f.tags.join(", ") });
        rows.push(text_row(
            "tags",
            "Develop tags",
            tags,
            None,
            "Derived from the stats (underexposed, blown-highlights, flat, warm-cast ...), as shown in search. Blown-highlights needs 5% of the frame at pure white.",
        ));
        body(rows, vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ImageStats, Sharpness};

    fn find<'a>(s: &'a Section, id: &str) -> Option<&'a Row> {
        s.rows.iter().find(|r| r.id == id).or_else(|| s.subsections.iter().find_map(|x| find(x, id)))
    }

    fn all_rows(s: &Section) -> Vec<&Row> {
        s.rows.iter().chain(s.subsections.iter().flat_map(all_rows)).collect()
    }

    fn measured() -> Measured {
        Measured {
            sharp: Some(Sharpness { overall: 50.0, best_region: 500.0 }),
            stats: Some(ImageStats { luma_mean: 120.0, luma_std: 50.0, clip_high: 0.01, bright_frac: 0.2, r_mean: 140.0, g_mean: 120.0, b_mean: 100.0, ..Default::default() }),
            tone: Some((0.8, 0.5, 0.4)),
            blown: Some(BlownArea { blown: 0.03, near_white: 0.06, largest_blown: 0.02, largest_near_white: 0.04 }),
            ..Default::default()
        }
    }

    fn report(m: Measured) -> Report {
        build_report("x.cr3", &FrameFacts::from_measured(m, Stored::default()), &presenters())
    }

    #[test]
    fn the_report_has_every_section_and_every_row_has_a_name_and_a_unit_or_text() {
        let r = report(measured());
        let ids: Vec<_> = r.sections.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["light", "detail", "colour", "shot", "library", "quality"]);
        for s in &r.sections {
            for row in all_rows(s) {
                assert!(!row.name.is_empty() && !row.id.is_empty());
                match &row.value {
                    Some(Value::Num(_)) => assert!(row.unit.is_some(), "{} has a number but no unit", row.id),
                    Some(Value::Text(t)) => assert!(!t.is_empty()),
                    None => {}
                }
            }
        }
        let light = &r.sections[0];
        let largest = find(light, "blown_largest").unwrap();
        assert_eq!(largest.value, Some(Value::Num(2.0)));
        assert!(largest.note.as_deref().unwrap().contains("embedded preview"));
        assert!(find(light, "near_white").unwrap().grade.is_none(), "ungraded stays a dash");
        assert!(find(light, "exposure_score").unwrap().grade.is_some());
    }

    #[test]
    fn a_missing_measurement_is_a_dash_not_a_crash() {
        let r = report(Measured::default());
        assert_eq!(r.sections.len(), 6);
        for s in r.sections.iter().filter(|s| s.id != "library") {
            for row in all_rows(s).into_iter().filter(|r| r.id != "tags" || r.value.is_some()) {
                assert!(row.value.is_none() && row.grade.is_none(), "{} should be a dash", row.id);
            }
        }
    }

    #[test]
    fn an_undecodable_frame_says_so() {
        let r = report(Measured { undecodable: true, ..Default::default() });
        assert!(r.status.is_some());
        assert!(report(measured()).status.is_none());
    }

    #[test]
    fn a_bigger_blown_patch_grades_lower_and_none_grades_full() {
        let g = |largest: f32| {
            let mut m = measured();
            m.blown = Some(BlownArea { largest_blown: largest, ..Default::default() });
            report(m).sections[0].subsections[1].rows[0].grade.unwrap()
        };
        assert_eq!(g(0.0), 4.0);
        assert!(g(0.005) > g(0.02) && g(0.02) > g(0.04));
        assert_eq!(g(0.2), 0.0);
    }

    #[test]
    fn blown_area_counts_toward_acceptability_and_rank_only_once_measured() {
        let q = |r: &Report| (find(&r.sections[5], "rank").unwrap().value.clone(), find(&r.sections[5], "acceptability").unwrap().value.clone());
        let mut unmeasured = measured();
        unmeasured.blown = None;
        let mut clean = measured();
        clean.blown = Some(BlownArea::default());
        let mut blown = measured();
        blown.blown = Some(BlownArea { blown: 0.2, near_white: 0.3, largest_blown: 0.15, largest_near_white: 0.2 });
        let (none, clean, bad) = (q(&report(unmeasured)), q(&report(clean)), q(&report(blown.clone())));
        assert_eq!(none, clean, "a frame not measured yet is not penalised: same as a clean one");
        let num = |v: &Option<Value>| match v { Some(Value::Num(n)) => *n, _ => panic!("{v:?}") };
        assert!(num(&bad.0) < num(&clean.0), "rank drops: {bad:?} vs {clean:?}");
        assert_eq!(num(&bad.1), 0.0, "acceptability is the weakest issue: a big blown patch is an F");
        let r = report(blown);
        assert!(r.sections[5].rows.iter().any(|row| row.id == "issue_blown"), "the issue is named");
    }

    /// A section for a subject nothing detects yet: it is left out until a
    /// frame has one, and no row is invented.
    struct Person;
    impl SectionPresenter for Person {
        fn id(&self) -> &'static str {
            "person"
        }
        fn title(&self) -> &'static str {
            "Person"
        }
        fn applies(&self, f: &FrameFacts) -> bool {
            f.subjects.iter().any(|s| s == "person")
        }
        fn present(&self, _: &FrameFacts) -> Body {
            body(vec![row("eyes", "Eyes open", Some(1.0), "of 1", None, "")], vec![])
        }
    }

    #[test]
    fn a_subject_section_appears_only_when_its_subject_does() {
        let mut ps = presenters();
        ps.push(Box::new(Person));
        let mut facts = FrameFacts::from_measured(measured(), Stored::default());
        assert_eq!(build_report("x", &facts, &ps).sections.len(), 6);
        facts.subjects.push("person".into());
        let r = build_report("x", &facts, &ps);
        assert_eq!(r.sections.last().unwrap().id, "person");
        assert_eq!(presenters().len(), 6, "no detector exists, so no shipped subject section");
    }

    #[test]
    fn the_shot_and_library_sections_show_what_the_catalog_holds() {
        let exif = storylight_ingest::capture::ExifFacts {
            make: Some("Canon".into()),
            model: Some("Canon EOS R5".into()),
            iso: Some(3200),
            shutter: Some("1/2000".into()),
            aperture: Some(2.8),
            focal_mm: Some(15.0),
            width: Some(8192),
            height: Some(5464),
            ..Default::default()
        };
        let stored = Stored { flag: 1, label: Some("Keeper".into()), exif: Some(exif), ..Default::default() };
        let r = build_report("x", &FrameFacts::from_measured(measured(), stored), &presenters());
        let get = |sec: &str, id: &str| find(r.sections.iter().find(|s| s.id == sec).unwrap(), id).unwrap().clone();
        assert_eq!(get("shot", "camera").value, Some(Value::Text("Canon EOS R5".into())));
        assert_eq!(get("shot", "iso").value, Some(Value::Num(3200.0)));
        assert_eq!(get("shot", "orientation").value, Some(Value::Text("landscape".into())));
        assert_eq!(get("shot", "megapixels").value, Some(Value::Num(44.8)));
        let tags = get("shot", "camera_tags").value;
        assert!(matches!(&tags, Some(Value::Text(t)) if t.contains("low-light") && t.contains("wide-angle") && t.contains("action")), "{tags:?}");
        assert_eq!(get("library", "flag").value, Some(Value::Text("pick".into())));
        assert_eq!(get("library", "label").value, Some(Value::Text("Keeper".into())));
    }

    #[test]
    fn the_text_form_lists_every_row_with_its_value_unit_and_grade() {
        let t = report(measured()).to_text();
        assert!(t.contains("Largest blown region: 2 % of frame  (grade "), "{t}");
        assert!(t.contains("Mean brightness: 120 of 255  (grade -)"), "{t}");
        assert!(t.contains("Light") && t.contains("Blown out") && t.contains("Quality summary"));
    }

    #[test]
    fn the_report_serialises_with_numbers_and_text_as_plain_values() {
        let j = serde_json::to_value(report(measured())).unwrap();
        let light = &j["sections"][0]["subsections"][1]["rows"][0];
        assert_eq!(light["id"], "blown_largest");
        assert!(light["value"].is_number());
        let tags = j["sections"][5]["rows"].as_array().unwrap().iter().find(|r| r["id"] == "tags").unwrap();
        assert!(tags["value"].is_string());
    }
}

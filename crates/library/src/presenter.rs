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
//! 0 (worst) to 4 (best) scale of the rest of the app. Whether a measure is graded at all is a property of the row
//! ([`Row::graded`], set by the presenter, #678), separate from the grade's value: a graded measure that could not
//! be measured has `graded: true` and no grade (the view shows a dash); a measure nothing grades has `graded: false`
//! and no grade cell. A value that could not be measured is `None` (a frame that won't decode has a report full of
//! dashes, not an error).
//!
//! ORDER (#678): in every section and subsection the graded rows come first, as one block, then the ungraded ones,
//! each block in the presenter's own order. [`section`] does it for every section a presenter builds, so a new one
//! follows the rule without thinking about it. A presenter that must keep an order for a reason would say so here
//! with the reason; none does yet.
//!
//! Every grade comes from a rubric (`crate::rubric`); the presenter only picks
//! which rubric scores which value.
//!
//! Tags: one section, marked chips-only, listing every search tag the frame has as one line of chips in the order
//! problems, people and faces, objects, look, camera facts (#677), each with its group (its colour), its tooltip and
//! the boxes it toggles. From the same function and the same stored inputs as `photo_search`
//! ([`crate::tags::FrameTags`]), so the report and search agree. A frame with no tags shows a dash.
//!
//! People and faces: a "People and faces" section on every frame (whether the
//! detectors are available, and what they found), plus a Person and a Face
//! section that appear only when one was detected. The report also carries
//! the boxes ([`Report::overlay`]) for the view to draw over the photo.
//!
//! Light (#679; it was Light and Tone): the one brightness, contrast and blown measurement. Six main rows, one per
//! idea: the rank's Exposure score, Brightness, Highlights blown (the raw's when there is one), Largest blown
//! region, Shadows clipped and Contrast, then Bright area and Dark area (ungraded); a collapsed Details subsection
//! holds the rest (what the blown share is judged on, the raw's per-channel counts, the preview's blown and
//! near-white numbers, the thumbnail's clipped highlights, Brightness deviation). The thumbnail numbers
//! (`crate::tone`, 320 px) are what the rank's exposure and contrast grades and the develop-state tags read, each
//! beside the grade it feeds and naming the tag that reads it. Each value is shown once: the rank's contrast and
//! colour sub-scores are those grades, so they have no rows of their own; Colour shows Colourfulness (its grade) and
//! the rest of the same measurement (saturation, channel means, cast).
//!
//! Not built, so not shown: by-zone light, "percentage sharp" (waits on the
//! focus map, TODO #164), other subjects (buildings, animals).

use std::path::Path;

use serde::Serialize;

use crate::analysis::{self, Measured, Want};
use crate::blown::BlownArea;
use crate::rawcheck::BlownSource;
use crate::rubric::blown::{BlownShare, LargestBlownRegion};
use crate::rubric::face::{EyesOpen, FaceAgainstRest, FaceBrightness, FaceSharpness, FaceSharpnessRank, FaceSides, FaceSpread};
use crate::rubric::subject::{SubjectBlownShare, SubjectLargestBlown};
use crate::subjects::{Rect, Subjects};
use crate::rubric::sharpness::SharpnessBuckets;
use crate::rubric::tone::{Colour as ColourRubric, Contrast as ContrastRubric, Exposure};
use crate::rubric::{AlreadyScored, Quantity, Rubric, Score, SubScoreRubric, Unit};
use crate::Issue;

/// What the view draws.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub path: String,
    /// Why most rows are dashes, when they are ("the preview could not be
    /// decoded"); `None` when the frame measured normally.
    pub status: Option<String>,
    pub sections: Vec<Section>,
    /// The detected people and faces, for drawing over the photo. `None` when
    /// the frame hasn't been measured for them.
    pub overlay: Option<Overlay>,
}

/// Boxes as fractions of the upright frame (0..1), as the photo is shown.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Overlay {
    pub persons: Vec<OverlayBox>,
    pub faces: Vec<OverlayBox>,
    /// The detected objects and animals (#677), each with its class so a chip can show just that class's boxes.
    pub objects: Vec<OverlayObject>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OverlayObject {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub score: f32,
    /// The class tag: `dog`, `wine-glass`.
    pub class: String,
    /// An animal: its chip and the `animal` chip both show it.
    pub animal: bool,
    /// "dog 0.87": the label drawn on the box.
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OverlayBox {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub score: f32,
    /// "Person 1", "Face 2": the subsection it is listed under.
    pub label: String,
    /// The face's five landmarks, (x, y) fractions; empty for a person.
    pub landmarks: Vec<[f32; 2]>,
    /// A face only the tiled pass found.
    pub tiled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Section {
    pub id: String,
    pub title: String,
    /// Rows directly under the title.
    pub rows: Vec<Row>,
    /// Groups within the section (Light has Details).
    pub subsections: Vec<Section>,
    /// The rows are lists of chips, drawn full width under the title with no name, value or grade columns (the Tags
    /// card, #677). The view needs to know no section by name for that.
    pub chips: bool,
    /// Starts collapsed (a Details subsection, #679); the view lets the user open it.
    pub collapsed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub value: Option<Value>,
    pub unit: Option<String>,
    /// Whether this measure is graded at all (#678). The view draws a grade cell only for a graded row; a graded row
    /// whose grade is `None` could not be measured, and shows a dash.
    pub graded: bool,
    /// 0 (worst) .. 4 (best), or `None` when nothing grades this value or it could not be measured.
    pub grade: Option<f32>,
    /// What it measures and how, for a tooltip.
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Value {
    Num(f64),
    Text(String),
    /// A list of chips (the Tags card): each a tag with its group (the colour), its tooltip, and the boxes it shows.
    Chips(Vec<Chip>),
}

/// A chip as text: the tag, then its number when it has one ("bird 92% x3", "sky 34% of frame").
fn chip_words(c: &Chip) -> String {
    match &c.note {
        Some(n) => format!("{} {n}", c.tag),
        None => c.tag.clone(),
    }
}

/// One tag as the Tags card draws it (#677).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Chip {
    pub tag: String,
    /// `problems`, `detected` (people, faces, objects), `look` or `camera`: the chip's colour.
    pub group: String,
    /// What it means and how it was measured.
    pub tip: String,
    /// The boxes it toggles on the photo: `person`, `face`, `animal` or an object's class; `None` for a chip with no
    /// boxes (not clickable).
    pub boxes: Option<String>,
    /// The user's hand correction of this tag (#691): `add` (a pencil mark), or `remove` (faded and struck through, click
    /// to restore); `None` for a tag as the analysis gave it.
    pub edit: Option<String>,
    /// The number behind the tag, shown beside it (#517): a detector's confidence as a whole percent ("92%", "92% x3" for three
    /// boxes, the times sign in the text), or for a region tag its share of the frame ("34% of frame"). `None` for a tag with no number.
    pub note: Option<String>,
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
    /// The frame's search tags by kind, from the stored inputs search reads.
    pub tags: crate::tags::FrameTags,
    /// Whether the person and face detectors are available now: the id of the
    /// models a fresh detection would carry, or why not.
    pub detector: Result<String, String>,
    /// What the catalog holds about the frame.
    pub stored: Stored,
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
    /// The image-stats pass's develop-state measures, as the catalog stores
    /// them (what develop-state search tags are derived from).
    pub stats: Option<crate::ImageStats>,
    /// Why the decoder refused the file, when it did.
    pub decode_error: Option<String>,
    /// The user's hand corrections of this photo's tags (#691).
    pub tag_corrections: crate::tags::TagCorrections,
}

impl FrameFacts {
    pub(crate) fn from_measured(m: Measured, stored: Stored, detector: Result<String, String>) -> FrameFacts {
        let any = m.sharp.is_some() || m.tone_scores().is_some();
        let parts = crate::rank_parts(&m);
        FrameFacts {
            tags: crate::tags::FrameTags::of(stored.exif.as_ref(), stored.stats.as_ref(), m.subjects.as_ref()).with_scene(m.scene.as_ref()).with_described(m.clip.as_ref()).corrected(&stored.tag_corrections),
            stored,
            sub: any.then_some((parts.0, parts.1, parts.2, parts.3)),
            rank: any.then_some(parts.4),
            issues: (m.sharp.is_some() || m.blown.is_some() || m.raw_blown.is_some() || m.subjects.is_some()).then(|| crate::issues_of(&m)),
            detector,
            measured: m,
        }
    }

    /// Decode (at most once) and read everything about `path`.
    pub(crate) fn gather(path: &Path, stored: Stored) -> FrameFacts {
        let want = Want { sharp: true, stats: true, blown: true, subjects: true };
        let m = analysis::measure(path, want);
        FrameFacts::from_measured(m, stored, crate::subjects::availability())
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
    /// Whether the section is one line of chips, drawn without the Measure / Value / Grade columns (the Tags card).
    fn chips_only(&self) -> bool {
        false
    }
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
    vec![
        Box::new(Tags),
        Box::new(Light),
        Box::new(Detail),
        Box::new(Colour),
        Box::new(SubjectsSummary),
        Box::new(PersonSection),
        Box::new(FaceSection),
        Box::new(Shot),
        Box::new(Library),
        Box::new(QualitySummary),
    ]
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
                Section { chips: p.chips_only(), ..section(p.id(), p.title(), b.rows, b.subsections) }
            })
            .collect(),
        overlay: facts.measured.subjects.as_ref().map(overlay_of),
    }
}

fn overlay_of(s: &Subjects) -> Overlay {
    let bx = |r: &Rect, score: f32, label: String, landmarks: Vec<[f32; 2]>, tiled: bool| OverlayBox {
        x1: r.x1,
        y1: r.y1,
        x2: r.x2,
        y2: r.y2,
        score,
        label,
        landmarks,
        tiled,
    };
    Overlay {
        objects: s
            .objects
            .iter()
            .map(|o| OverlayObject {
                x1: o.rect.x1,
                y1: o.rect.y1,
                x2: o.rect.x2,
                y2: o.rect.y2,
                score: o.score,
                class: o.class.clone(),
                animal: o.animal,
                label: format!("{} {:.2}", o.class, o.score),
            })
            .collect(),
        persons: s.persons.iter().enumerate().map(|(i, p)| bx(&p.rect, p.score, format!("Person {}", i + 1), vec![], false)).collect(),
        faces: s
            .faces
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let lm = f.landmarks.map(|l| l.iter().map(|(x, y)| [*x, *y]).collect()).unwrap_or_default();
                bx(&f.rect, f.score, format!("Face {}", i + 1), lm, f.tiled)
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
            // The Tags card reads best by group (what the colours mean on screen): one line per group, in the card's order.
            if s.chips {
                let chips: Vec<&Chip> = s.rows.iter().filter_map(|r| if let Some(Value::Chips(c)) = &r.value { Some(c) } else { None }).flatten().collect();
                if chips.is_empty() {
                    out.push_str(&format!("{pad}  -\n"));
                }
                for (group, name) in [("problems", "Problems"), ("detected", "Detected"), ("look", "Look"), ("camera", "Camera facts")] {
                    let tags: Vec<String> = chips.iter().filter(|c| c.group == group).map(|c| chip_words(c)).collect();
                    if !tags.is_empty() {
                        out.push_str(&format!("{pad}  {name}: {}\n", tags.join(", ")));
                    }
                }
                return;
            }
            for r in &s.rows {
                let value = match &r.value {
                    Some(Value::Num(n)) => format!("{n}"),
                    Some(Value::Text(t)) => t.clone(),
                    Some(Value::Chips(c)) => c.iter().map(chip_words).collect::<Vec<_>>().join(", "),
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


/// A row's grade and whether the measure is graded at all (#678): what [`graded`] makes, or `None` for a measure
/// nothing grades.
#[derive(Clone, Copy)]
struct Grade {
    graded: bool,
    value: Option<f32>,
}

trait IntoGrade {
    fn into_grade(self) -> Grade;
}

impl IntoGrade for Grade {
    fn into_grade(self) -> Grade {
        self
    }
}

/// `None`: nothing grades this measure. (`Some` is a grade already worked out.)
impl IntoGrade for Option<f32> {
    fn into_grade(self) -> Grade {
        Grade { graded: self.is_some(), value: self }
    }
}

fn row(id: &str, name: &str, value: Option<f64>, unit: &str, grade: impl IntoGrade, note: &str) -> Row {
    let grade = grade.into_grade();
    Row {
        id: id.into(),
        name: name.into(),
        value: value.map(Value::Num),
        unit: (!unit.is_empty()).then(|| unit.to_string()),
        graded: grade.graded,
        grade: grade.value,
        note: (!note.is_empty()).then(|| note.to_string()),
    }
}

/// "bird 0.82 (14% of frame); dog 0.53 (23%)", or "none".
fn objects_text(s: &crate::subjects::Subjects) -> String {
    if s.objects.is_empty() {
        return "none".to_string();
    }
    s.objects
        .iter()
        .map(|o| format!("{} {:.2} ({:.0}% of frame)", o.class, o.score, o.rect.area() * 100.0))
        .collect::<Vec<_>>()
        .join("; ")
}

fn text_row(id: &str, name: &str, value: Option<String>, grade: impl IntoGrade, note: &str) -> Row {
    let grade = grade.into_grade();
    Row {
        id: id.into(),
        name: name.into(),
        value: value.map(Value::Text),
        unit: None,
        graded: grade.graded,
        grade: grade.value,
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

/// A row's grade: what `rubric` scores the value, with no value when there is nothing to score. The row is graded
/// either way (#678). Every grade in the report comes through here.
fn graded<R: Rubric>(rubric: &R, value: Option<f64>) -> Grade {
    Grade { graded: true, value: value.and_then(|v| rubric.score(Quantity::new(v, rubric.unit()))).map(Score::get) }
}

/// A section, its rows with the graded ones first as one block (a stable split: each block keeps the presenter's
/// order), and the same inside every subsection (#678).
fn section(id: &str, title: &str, mut rows: Vec<Row>, subsections: Vec<Section>) -> Section {
    let (mut first, rest): (Vec<Row>, Vec<Row>) = rows.drain(..).partition(|r| r.graded);
    first.extend(rest);
    Section { id: id.into(), title: title.into(), rows: first, subsections, chips: false, collapsed: false }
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
        let preview: Option<&BlownArea> = f.measured.blown.as_ref();
        // What the frame is judged on: the raw's area when there is one, else
        // the preview's (`rawcheck::blown_for_scoring`).
        let judged = crate::rawcheck::blown_for_scoring(&f.measured);
        let b: Option<&BlownArea> = judged.as_ref().map(|j| &j.0);
        let source = judged.as_ref().map(|j| &j.1);
        let exposure = f.sub.map(|p| p.1);
        // The thumbnail's numbers (`crate::tone`), each with the grade it feeds and the develop-state tag that reads
        // it. The grades are judged from the stored measurement on every read (`crate::rubric::tone`).
        let t = f.measured.current_stats();
        let exposure_grade = t
            .and_then(|t| {
                Exposure.score(
                    Quantity::new(t.clip_high, Unit::FrameFraction),
                    Quantity::new(t.clip_low, Unit::FrameFraction),
                    Quantity::new(t.luma_mean, Unit::MeanBrightness),
                )
            })
            .map(Score::get);
        let share = |v: Option<f64>| v.map(|v| round(v * 100.0, 2));

        let (blown_main, mut details) = blown_rows(b, source, preview, f);
        // the thumbnail's clipped highlights: the exposure grade's input, not the judged blown share above
        details.push(row(
            "hi_clip_thumb",
            "Clipped highlights (thumbnail)",
            share(t.map(|t| t.clip_high)),
            "% of frame",
            exposure_grade,
            &format!("Pixels at brightness 251 or more. {THUMB} Feeds the exposure grade, judged with clipped shadows and mean brightness: more than 1% starts to cost. 5% or more is tagged blown-highlights. This is not the Highlights blown row above, which is the raw's when there is one; the exposure grade still reads this thumbnail number (making it read the judged share would change ranks, and is a separate decision)."),
        ));
        details.push(row(
            "brightness_std",
            "Brightness deviation",
            t.map(|t| round(t.luma_std, 1)),
            "of 255",
            None,
            &format!("Standard deviation of brightness, the other contrast measure. {THUMB} Not graded and no longer tags anything (flat and high-contrast read the spread, the Contrast row, #193)."),
        ));

        details.push(row(
            "corner_dark",
            "Dark corners",
            share(t.map(|t| t.corner_dark)),
            "% darker",
            None,
            &format!("How much darker the corners are than the picture just inside them, on the best side (the top, bottom, left or right: both its corners must be dark, so a dark tree in one is not it). 0% is no darker, 100% is black; a corner is judged only where the picture inside it is bright enough to say. {THUMB} A lens's own vignetting stays under about 30%. More than 75% is tagged dark-corners: a filter, hood or holder in the way (#689)."),
        ));

        let mut rows = vec![
            row(
                "exposure_score",
                "Exposure score (rank)",
                exposure.map(|e| round(e as f64, 2)),
                "0-1",
                graded(&SubScoreRubric, exposure.map(f64::from)),
                "The rank's exposure sub-score: the exposure grade (Brightness, Shadows clipped and the thumbnail's clipped highlights under Details, over four), capped by the blown-area grade (Highlights blown and Largest blown region: the raw's when there is one, else the preview's) and by the light on the judged person and face.",
            ),
            row(
                "brightness",
                "Brightness",
                t.map(|t| round(t.luma_mean, 1)),
                "of 255",
                exposure_grade,
                &format!("The mean. {THUMB} Feeds the exposure grade: below 70 or above 190 starts to cost, softly, so low-key and high-key frames are not ruled out. Below 60 is tagged underexposed, above 195 overexposed."),
            ),
        ];
        rows.extend(blown_main);
        rows.push(row(
            "shadows_clipped",
            "Shadows clipped",
            share(t.map(|t| t.clip_low)),
            "% of frame",
            exposure_grade,
            &format!("Pixels at brightness 4 or less. {THUMB} Feeds the exposure grade: more than 2% starts to cost. 5% or more is tagged crushed-blacks."),
        ));
        rows.push(row(
            "contrast",
            "Contrast",
            t.map(|t| round(t.luma_spread, 0)),
            "of 255",
            graded(&ContrastRubric, t.map(|t| t.luma_spread)),
            &format!("The brightness spread: the 95th percentile minus the 5th. {THUMB} The contrast grade: 0 at a spread of 30 or less, 4 at 160 or more. Below 123 is tagged flat, above 226 high-contrast."),
        ));
        rows.push(row("bright_area", "Bright area", share(t.map(|t| t.bright_frac)), "% of frame", None, &format!("Pixels above three-quarter brightness (192). {THUMB} More than 60% is tagged high-key.")));
        rows.push(row("dark_area", "Dark area", share(t.map(|t| t.dark_frac)), "% of frame", None, &format!("Pixels below quarter brightness (64). {THUMB} More than 60% is tagged low-key.")));

        let details = Section { collapsed: true, ..section("light-details", "Details", details, vec![]) };
        body(rows, vec![details])
    }
}

/// The blown rows, as (main, details): the judged share and largest region are Light's own rows (the raw's when
/// there is one); what the frame is judged on and where it came from, the raw's own counts per channel when it was
/// measured, and the preview's numbers go under Details.
fn blown_rows(b: Option<&BlownArea>, source: Option<&BlownSource>, preview: Option<&BlownArea>, f: &FrameFacts) -> (Vec<Row>, Vec<Row>) {
    let (tag, how) = match source {
        Some(BlownSource::Raw) => (
            " (raw)".to_string(),
            "Counted on this frame's raw sensor data: the share of the image where every colour channel (red, both greens, blue) is at the sensor's white level, so nothing is left to recover.".to_string(),
        ),
        Some(BlownSource::RawInferred { from }) => (
            format!(" (inferred from {from})"),
            format!("Not measured on this frame. {from}, in the same stack at the same exposure with at least as much blown in its preview, is clean in its raw; these are its numbers, and this frame has no more."),
        ),
        Some(BlownSource::Preview { likely_clipped_from }) => (
            " (preview)".to_string(),
            match likely_clipped_from {
                Some(from) => format!("Pure white (brightness 251 or more) on a 512 px copy of the camera's embedded preview. Its raw is not checked yet; {from}, in the same stack at the same exposure, is clipped in its raw, so this one likely is too."),
                None => "Pure white (brightness 251 or more) on a 512 px copy of the camera's embedded preview: no raw measure (a preview the camera shows clean is taken as clean in the raw and not checked; a JPEG or TIFF has no raw).".to_string(),
            },
        ),
        None => (String::new(), "Not measured yet.".to_string()),
    };
    let mut rows = vec![
        text_row(
            "blown_source",
            "Judged on",
            source.map(|s| s.describe()),
            None,
            "Which measure the blown grades, the issue and the rank use: the raw's when there is one (measured on this frame, or inferred from a sibling and named), otherwise the camera's preview.",
        ),
    ];
    if let Some(crate::rawcheck::RawBlown::Measured { clip: c }) = &f.measured.raw_blown {
        let raw = "Counted on this frame's raw sensor data (photosites at 99.5% of the white level or more). Not graded: only every channel clipped is graded as blown.";
        rows.push(row("raw_any", "Any channel clipped (raw)", pct(Some(c.any)), "% of frame", None, &format!("{raw} One channel clipped, usually green, still has detail in the other two, and highlight recovery rebuilds it.")));
        rows.push(row("raw_any_largest", "Largest region, any channel clipped (raw)", pct(Some(c.largest_any)), "% of frame", None, raw));
        for (id, name, v) in [("raw_r", "Red clipped (raw)", c.r), ("raw_g1", "Green 1 clipped (raw)", c.g1), ("raw_g2", "Green 2 clipped (raw)", c.g2), ("raw_b", "Blue clipped (raw)", c.b)] {
            rows.push(row(id, name, pct(Some(v)), "% of channel", None, raw));
        }
    }
    let p_note = "Camera's embedded preview, not the raw.";
    if !matches!(source, Some(BlownSource::Preview { .. }) | None) {
        rows.push(row("preview_blown_largest", "Largest blown region (preview)", pct(preview.map(|b| b.largest_blown)), "% of frame", None, &format!("Brightness 251 or more on a 512 px copy of the preview. Not graded: this frame is judged on the raw. {p_note}")));
        rows.push(row("preview_blown", "Blown pixels (preview)", pct(preview.map(|b| b.blown)), "% of frame", None, &format!("Not graded: this frame is judged on the raw. {p_note}")));
    }
    rows.push(row(
        "near_white_largest",
        "Largest near-white region (preview)",
        pct(preview.map(|b| b.largest_near_white)),
        "% of frame",
        None,
        &format!("The biggest connected patch at brightness 235 or more: a looser band, so a patch just under the clip shows. {p_note}"),
    ));
    rows.push(row("near_white", "Near-white pixels (preview)", pct(preview.map(|b| b.near_white)), "% of frame", None, &format!("Pixels at brightness 235 or more. {p_note}")));
    let main = vec![
        row("blown", &format!("Highlights blown{tag}"), pct(b.map(|b| b.blown)), "% of frame", graded(&BlownShare, b.map(|b| b.blown as f64)), &format!("The share of the frame that is blown, on what the frame is judged on (Details says which). {how}")),
        row(
            "blown_largest",
            &format!("Largest blown region{tag}"),
            pct(b.map(|b| b.largest_blown)),
            "% of frame",
            graded(&LargestBlownRegion, b.map(|b| b.largest_blown as f64)),
            &format!("The biggest connected blown patch. One large patch counts more than the same area as scattered sparkle. {how}"),
        ),
    ];
    (main, rows)
}

/// Where every Light and Colour thumbnail number comes from.
const THUMB: &str = "On the 320 px thumbnail of the camera's embedded preview (the grid's), not the raw.";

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
                    "The rank's continuous sharpness sub-score: a log ramp over the sharpest region, or, when the frame has a judged face, over the face's sharpness instead (Face: 'Face sharpness in the rank'). Capped by the judged face's eyes grade when the eyes look closed.",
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
        let s = f.measured.current_stats();
        let cast = s.map(|s| {
            let tags = crate::tags_from_stats(s);
            if tags.iter().any(|t| t == "warm-cast") {
                "warm"
            } else if tags.iter().any(|t| t == "cool-cast") {
                "cool"
            } else {
                "neutral"
            }
            .to_string()
        });
        let colourfulness = s.map(|s| round(s.colourfulness, 1));
        body(
            vec![
                row(
                    "colourfulness",
                    "Colourfulness",
                    colourfulness,
                    "index",
                    graded(&ColourRubric, s.map(|s| s.colourfulness)),
                    &format!("Hasler-Susstrunk colourfulness: about 0 for grey, 100 or more for vivid. {THUMB} The colour grade: 4 at 80 or more; a mild reward with a low weight in the rank."),
                ),
                row("chroma", "Saturation", s.map(|s| round(s.chroma_mean * 100.0, 1)), "% mean", None, &format!("Mean saturation across the frame. {THUMB} Below 10% is tagged muted, above 35% vivid.")),
                row("r_mean", "Mean red", s.map(|s| round(s.r_mean, 1)), "of 255", None, THUMB),
                row("g_mean", "Mean green", s.map(|s| round(s.g_mean, 1)), "of 255", None, THUMB),
                row("b_mean", "Mean blue", s.map(|s| round(s.b_mean, 1)), "of 255", None, THUMB),
                text_row("cast", "Colour cast", cast, None, "Warm or cool when mean red and blue differ by more than 25 of 255 (tagged warm-cast or cool-cast)."),
            ],
            vec![],
        )
    }
}

/// The most people or faces listed one by one; the rest are counted.
const MAX_LISTED: usize = 10;

fn rect_text(r: &Rect) -> String {
    format!(
        "left {:.0}%, top {:.0}%, right {:.0}%, bottom {:.0}%",
        r.x1 * 100.0,
        r.y1 * 100.0,
        r.x2 * 100.0,
        r.y2 * 100.0
    )
}

fn yes_no(b: bool) -> String {
    if b { "yes" } else { "no" }.to_string()
}

/// Whether the detectors ran on this frame, what with, and what they found.
/// On every frame, so a frame with nobody in it says so, and a machine without
/// the models says why.
struct SubjectsSummary;

impl SectionPresenter for SubjectsSummary {
    fn id(&self) -> &'static str {
        "subjects"
    }
    fn title(&self) -> &'static str {
        "People and faces"
    }
    fn applies(&self, _: &FrameFacts) -> bool {
        true
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let s = f.measured.subjects.as_ref();
        // Which models made this record, read from its id.
        let made_with = |s: &crate::subjects::Subjects| {
            let mut parts = vec!["YuNet (faces)"];
            if s.persons_searched {
                parts.insert(0, "RT-DETRv2 r18 (people)");
            }
            if s.models.contains("facemesh_v2") {
                parts.push("Face Mesh + Blendshapes (eyes)");
            }
            parts.join(" + ")
        };
        let detector = match (s, &f.detector) {
            (Some(s), Ok(_)) => format!("{}, on the {}", made_with(s), s.provider.to_uppercase()),
            (Some(s), Err(why)) => format!("not available now ({why}); showing what {} found earlier, on the {}", made_with(s), s.provider.to_uppercase()),
            (None, Ok(_)) if f.measured.undecodable => "available, but the preview could not be decoded".to_string(),
            (None, Ok(id)) if f.measured.subjects_failed.as_deref() == Some(id.as_str()) => {
                "available, but the detection failed on this frame with these models (it is tried again when the models change)".to_string()
            }
            (None, Ok(_)) => "available; this frame hasn't been measured yet".to_string(),
            (None, Err(why)) => format!("detector not available: {why}"),
        };
        let note = "Found on a 1280 px upright copy of the camera's embedded preview. Faces: YuNet, confidence 0.6 or more. People, when the person model is installed: RT-DETRv2 r18, 0.4 or more (0.6 for a box under 1% of the frame), or 0.25 or more for a box of a tenth of the frame or more; a face with no person box also counts as a person. Eyes, when the eye models are installed: MediaPipe Face Mesh and Blendshapes on each face 64 px or taller.";
        let people = s.filter(|s| s.persons_searched).map(|s| s.persons.len() as f64);
        let tiled_note = if s.map_or(true, |s| s.persons_searched) {
            "Runs only when a person is found and no face: the frame cut into 640 px tiles of a 1280 px copy, for faces too small for one whole-frame pass; a face only it finds is kept from 0.8."
        } else {
            "Without the person model, runs whenever the whole-frame pass finds no face: the frame cut into 640 px tiles of a 1280 px copy, for faces too small for one whole-frame pass; a face only it finds is kept from 0.8."
        };
        body(
            vec![
                text_row("detector", "Detector", Some(detector), None, note),
                row(
                    "people",
                    "People found",
                    people,
                    "people",
                    None,
                    "RT-DETRv2's people. A dash when the person model isn't installed: people weren't looked for.",
                ),
                row("faces", "Faces found", s.map(|s| s.faces.len() as f64), "faces", None, note),
                text_row(
                    "objects",
                    "Objects found",
                    s.filter(|s| s.persons_searched).map(objects_text),
                    None,
                    "Animals and things RT-DETRv2 found, each with its confidence and share of the frame (animals from 0.5, other things from 0.75; an animal mostly inside a person's box is dropped as a costume). A tag from a low score is a guess: judge it by eye.",
                ),
                text_row("tiled", "Tiled face pass", s.map(|s| yes_no(s.tiled)), None, tiled_note),
                text_row("models", "Models", s.map(|s| s.models.clone()), None, "The model files (sha256 prefix) and detection rules that produced these detections. A change re-measures the frame."),
            ],
            vec![],
        )
    }
}

/// Each person found, most confident first. The first is the one the frame is
/// judged on (`rubric::subject::judged`).
struct PersonSection;

impl SectionPresenter for PersonSection {
    fn id(&self) -> &'static str {
        "person"
    }
    fn title(&self) -> &'static str {
        "Person"
    }
    fn applies(&self, f: &FrameFacts) -> bool {
        f.measured.subjects.as_ref().is_some_and(|s| !s.persons.is_empty())
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let s = f.measured.subjects.as_ref().expect("applies checked it");
        let box_note = "Inside the person's box, as a share of the box, on the 1280 px upright copy of the embedded preview. Blown is brightness 251 or more, near-white 235 or more, the same lines as the whole frame's.";
        let subs = s
            .persons
            .iter()
            .take(MAX_LISTED)
            .enumerate()
            .map(|(i, p)| {
                let b = p.blown;
                let sb = |v: Option<f32>| v.map(f64::from);
                section(
                    &format!("person-{}", i + 1),
                    &if i == 0 { "Person 1 (judged)".to_string() } else { format!("Person {}", i + 1) },
                    vec![
                        row(&format!("person{}_score", i + 1), "Confidence", Some(round(p.score as f64, 2)), "0-1", None, "RT-DETRv2's confidence that this is a person."),
                        row(&format!("person{}_share", i + 1), "Share of frame", pct(Some(p.rect.area())), "% of frame", None, "The box's area."),
                        text_row(&format!("person{}_box", i + 1), "Box", Some(rect_text(&p.rect)), None, "Edges as a share of the upright frame's width and height."),
                        row(
                            &format!("person{}_blown_largest", i + 1),
                            "Largest blown region on the person",
                            pct(b.map(|b| b.largest_blown)),
                            "% of person",
                            graded(&SubjectLargestBlown, sb(b.map(|b| b.largest_blown))),
                            box_note,
                        ),
                        row(&format!("person{}_blown", i + 1), "Blown on the person", pct(b.map(|b| b.blown)), "% of person", graded(&SubjectBlownShare, sb(b.map(|b| b.blown))), box_note),
                        row(&format!("person{}_near_white_largest", i + 1), "Largest near-white region on the person", pct(b.map(|b| b.largest_near_white)), "% of person", None, box_note),
                        row(&format!("person{}_near_white", i + 1), "Near-white on the person", pct(b.map(|b| b.near_white)), "% of person", None, box_note),
                    ],
                    vec![],
                )
            })
            .collect();
        let mut rows = vec![];
        if s.persons.len() > MAX_LISTED {
            rows.push(text_row("person_more", "More people", Some(format!("{} more, not listed", s.persons.len() - MAX_LISTED)), None, ""));
        }
        body(rows, subs)
    }
}

/// Each face found, largest first. The frame is judged on the largest
/// confident one, if it is big enough (`rubric::face::judged`).
struct FaceSection;

impl SectionPresenter for FaceSection {
    fn id(&self) -> &'static str {
        "face"
    }
    fn title(&self) -> &'static str {
        "Face"
    }
    fn applies(&self, f: &FrameFacts) -> bool {
        f.measured.subjects.as_ref().is_some_and(|s| !s.faces.is_empty())
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let s = f.measured.subjects.as_ref().expect("applies checked it");
        let judged = crate::rubric::face::judged(s).and_then(|j| s.faces.iter().position(|f| std::ptr::eq(f, j)));
        let light = "The face's central 70% (hair and background at the box's edges left out), cut from the full-size embedded preview and scaled to at most 256 px.";
        let names = ["right eye", "left eye", "nose", "right mouth corner", "left mouth corner"];
        let best = f.measured.sharp.map(|s| s.best_region);
        let subs = s
            .faces
            .iter()
            .take(MAX_LISTED)
            .enumerate()
            .map(|(i, face)| {
                let n = i + 1;
                let id = |k: &str| format!("face{n}_{k}");
                let ev = |v: Option<f32>| v.map(|v| round(v as f64, 2));
                let title = match (i, judged) {
                    (i, Some(j)) if i == j => format!("Face {n} (judged)"),
                    (0, None) => "Face 1 (not judged: too small or too unsure)".to_string(),
                    _ => format!("Face {n}"),
                };
                section(
                    &format!("face-{n}"),
                    &title,
                    vec![
                        row(&id("score"), "Confidence", Some(round(face.score as f64, 2)), "0-1", None, "YuNet's confidence that this is a face."),
                        text_row(&id("tiled"), "Found by the tiled pass", Some(yes_no(face.tiled)), None, "Only the tiled pass found it (kept from confidence 0.8)."),
                        row(&id("share"), "Share of frame", pct(Some(face.rect.area())), "% of frame", None, "The face box's area."),
                        row(&id("height"), "Height", pct(Some(face.rect.height())), "% of frame height", None, "The frame is judged on its largest face with a confidence of 0.75 or more, if it is at least 4% of the frame's short side."),
                        text_row(&id("px"), "Size in the preview", Some(format!("{} x {} px", face.px.0, face.px.1)), None, "The face box in the full-size embedded preview."),
                        text_row(&id("box"), "Box", Some(rect_text(&face.rect)), None, "Edges as a share of the upright frame's width and height."),
                        row(&id("luma"), "Face brightness", face.luma.map(|v| round(v as f64, 1)), "of 255", graded(&FaceBrightness, face.luma.map(f64::from)), light),
                        row(
                            &id("vs_rest"),
                            "Face against the rest of the frame",
                            ev(face.vs_rest_ev),
                            "stops",
                            graded(&FaceAgainstRest, face.vs_rest_ev.map(f64::from)),
                            "Mean light on the face's central part against everything outside the face box (1280 px copy), in stops of linear light. Below 0 is a face darker than its surroundings.",
                        ),
                        row(
                            &id("spread"),
                            "Light spread across the face",
                            ev(face.spread_ev),
                            "stops",
                            graded(&FaceSpread, face.spread_ev.map(f64::from)),
                            "The 90th over the 10th percentile of linear light across the face's central part, cut into 8 by 8 blocks so the eyes and brows average out, in stops: hard shadows (a hat brim, a sun patch) spread it.",
                        ),
                        row(
                            &id("left_right"),
                            "Left against right",
                            ev(face.left_right_ev),
                            "stops",
                            graded(&FaceSides, face.left_right_ev.map(f64::from)),
                            "The viewer's left half of the face against the right, split at the nose, in stops; above 0 is a brighter left.",
                        ),
                        row(&id("top_bottom"), "Top against bottom", ev(face.top_bottom_ev), "stops", None, "The top half against the bottom, split at the nose; below 0 is a darker top (a brim's shadow). Shown, not graded."),
                        row(
                            &id("sharp"),
                            "Face sharpness",
                            face.sharp.map(|v| round(v, 1)),
                            "variance of Laplacian",
                            graded(&FaceSharpness, face.sharp),
                            "The frame's sharpness measure inside the face box, at the 1000 px grid's scale (so it compares with the sharpest region).",
                        ),
                        row(
                            &id("sharp_vs_best"),
                            "Face sharpness against the sharpest region",
                            face.sharp.zip(best).filter(|(_, b)| *b > 0.0).map(|(v, b)| round(v / b * 100.0, 1)),
                            "% of sharpest region",
                            None,
                            "Skin has less texture than leaves or lace, so a sharp face is usually well under 100%.",
                        ),
                        row(
                            &id("sharp_rank"),
                            "Face sharpness in the rank",
                            face.sharp.filter(|_| judged == Some(i)).map(|v| round(v, 1)),
                            "variance of Laplacian",
                            graded(&FaceSharpnessRank, face.sharp.filter(|_| judged == Some(i))),
                            "For the judged face, the rank's sharpness sub-score is this face's sharpness instead of the whole frame's, graded on a wider ramp (0 at 5, 4 at 800) so faces that are all sharp enough still separate; capped by the eyes' grade. A dash for a face that isn't judged.",
                        ),
                        row(
                            &id("eyes"),
                            "Eyes closed",
                            face.eyes.as_ref().and_then(crate::rubric::face::blink_of).map(|v| round(v as f64, 2)),
                            "0 open - 1 closed",
                            graded(&EyesOpen, face.eyes.as_ref().and_then(crate::rubric::face::blink_of).map(f64::from)),
                            "The more-closed eye's blink coefficient (MediaPipe Face Mesh + Blendshapes on a 256 px crop turned so the eyes are level). It reads the lids, so a look down far enough to lower them reads the same; here the frame is judged alone, where lowered lids on a head bowed 8 degrees or more count as looking down. The stack's ranking also asks the frames beside it: lids lowered for 3 frames in a row or more are a held pose, not a blink. A dash when the eye models aren't installed, the face is under 64 px, or the mesh couldn't follow the face (confidence under 0.5).",
                        ),
                        text_row(
                            &id("eye_detail"),
                            "Eye readings",
                            face.eyes.as_ref().map(|e| {
                                let pitch = e.pitch.map(|p| format!(", head pitch {p:+.0} deg")).unwrap_or_default();
                                format!(
                                    "blink {:.2} / {:.2}, look down {:.2} / {:.2}, opening {:.2} / {:.2}, mesh confidence {:.2}{pitch}",
                                    e.blink[0], e.blink[1], e.look_down[0], e.look_down[1], e.aspect[0], e.aspect[1], e.mesh_face
                                )
                            }),
                            None,
                            "Blink and look-down are MediaPipe's eyeBlinkLeft / Right and eyeLookDownLeft / Right; opening is each eye's lid gap over its width, the viewer's left eye first; mesh confidence is how sure Face Mesh was the crop held a face; head pitch is the head's tilt against the camera from the mesh, positive tipped down (a rough angle).",
                        ),
                        text_row(
                            &id("eye_sharp"),
                            "Eye sharpness",
                            face.eyes.as_ref().and_then(|e| e.eye_sharp).map(|s| {
                                let face_sharp = face.sharp.filter(|v| *v > 0.0);
                                let vs = face_sharp.map(|f| format!(", {:.0}% of the face's own sharpness", s[0].max(s[1]) / f * 100.0)).unwrap_or_default();
                                format!("{:.0} / {:.0}{vs}", s[0], s[1])
                            }),
                            None,
                            "Variance of the Laplacian of a patch around each eye (the viewer's left eye first), cut from the full-size preview and brought to 48 px across the eye so big and small faces read alike. Compare frames of one stack, not photos of different light: noise raises it (a sharp ear with soft eyes reads soft here, because only the eye is read). A dash when the eye models aren't installed, an eye is under 20 px across in the preview, or the frame was measured before eyes were read for sharpness. Numbers only until they are checked against JW's picks.",
                        ),
                        text_row(
                            &id("expression"),
                            "Expression",
                            face.eyes.as_ref().and_then(|e| {
                                let x = e.expression.as_ref()?;
                                let words = crate::expression::shipped_words(e);
                                let nums = format!(
                                    "smile {:.2} / {:.2}, jaw open {:.2}, squint {:.2} / {:.2}, brows {:.2} / {:.2} / {:.2}",
                                    x.smile[0], x.smile[1], x.mouth_open, x.squint[0], x.squint[1], x.brows[0], x.brows[1], x.brows[2]
                                );
                                Some(if words.is_empty() { nums } else { format!("{}: {nums}", words.join(", ")) })
                            }),
                            None,
                            "MediaPipe's Blendshapes for the face, each 0 to 1 (smile and squint left / right, brows inner / outer left / outer right). Only 'smiling' (smile 0.45 or more) and 'eyes closed' are named: on JW's faces the other readings (squint, raised brows, jaw open) did not match what the faces showed, so they are numbers only. A dash when the eye models aren't installed, the face is under 64 px, or the frame was measured before expressions were read.",
                        ),
                        text_row(
                            &id("gaze"),
                            "Looking",
                            face.eyes.as_ref().and_then(|e| e.look.as_ref().map(|l| {
                                let g = crate::expression::gaze_of(l);
                                let (x, y) = crate::expression::gaze_degrees(e, &g);
                                format!("{x:+.0} across, {y:+.0} down (head yaw {:+.0} deg; MediaPipe's own look {:+.2} across, {:+.2} down)", g.yaw, g.blend[0], g.blend[1])
                            })),
                            None,
                            "A rough estimate in degrees from straight at the lens, positive to the viewer's right and down: the head's turn from the mesh plus where the irises sit in the eyes. Numbers only: as a 'looking at the camera' call it was wrong on most faces near its limit (lowered lids put the iris at the lids' middle), so it is not a tag.",
                        ),
                        text_row(
                            &id("landmarks"),
                            "Landmarks",
                            face.landmarks.map(|lm| {
                                lm.iter().zip(names).map(|((x, y), n)| format!("{n} ({:.0}%, {:.0}%)", x * 100.0, y * 100.0)).collect::<Vec<_>>().join("; ")
                            }),
                            None,
                            "YuNet's five points, the subject's right and left, as a share of the upright frame.",
                        ),
                    ],
                    vec![],
                )
            })
            .collect();
        let mut rows = vec![];
        if s.faces.len() > MAX_LISTED {
            rows.push(text_row("face_more", "More faces", Some(format!("{} more, not listed", s.faces.len() - MAX_LISTED)), None, ""));
        }
        body(rows, subs)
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
            2 => "keep",
            -1 => "reject",
            _ => "undecided",
        };
        body(
            vec![
                text_row("flag", "Flag", Some(flag.to_string()), None, "Your pick, keep or reject."),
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
                "The weakest link: the lowest issue score, or 4 when no issue is found. The issues: softness, blown area, and the light, sharpness and eyes of the judged person and face. A frame not measured yet for one of them, or with nobody in it, is not penalised for it.",
            ),
        ];
        for i in f.issues.iter().flatten() {
            rows.push(text_row(&format!("issue_{}", i.kind), &format!("Issue: {}", i.kind), Some(i.detail.clone()), graded(&AlreadyScored, Some(i.score as f64)), ""));
        }
        body(rows, vec![])
    }
}

/// Every search tag the frame has, as one line of chips in the order of [`crate::tags::KINDS`] (problems, people and
/// faces, objects, look, camera facts), each coloured by its kind and carrying its own tooltip (#677). A frame with
/// none has a dash; a kind not yet measured just has no chips.
struct Tags;

impl SectionPresenter for Tags {
    fn id(&self) -> &'static str {
        "tags"
    }
    fn title(&self) -> &'static str {
        "Tags"
    }
    fn applies(&self, _: &FrameFacts) -> bool {
        true
    }
    fn chips_only(&self) -> bool {
        true
    }
    fn present(&self, f: &FrameFacts) -> Body {
        let subjects = f.measured.subjects.as_ref();
        // The boxes a tag can show: only when the detector has some to draw.
        let boxes = |tag: &str| -> Option<String> {
            let s = subjects?;
            match tag {
                "person" | "people" => (!s.persons.is_empty()).then(|| "person".to_string()),
                "face" => (!s.faces.is_empty()).then(|| "face".to_string()),
                "animal" => s.objects.iter().any(|o| o.animal).then(|| "animal".to_string()),
                "no-people" => None,
                other => s.objects.iter().any(|o| o.class == other).then(|| other.to_string()),
            }
        };
        // The number behind a tag (#517): a confidence for what a detector found, a share for what the region model measured. The
        // chip's tip says which it is, so the two numbers are not confused.
        let note = |tag: &str| -> Option<(String, String)> {
            if let Some((score, n)) = subjects.and_then(|s| crate::tags::tag_confidence(s, tag)) {
                let words = crate::tags::confidence_words(score, n);
                let many = if n > 1 { format!(" It found {n} boxes; the best one's score is shown.") } else { String::new() };
                return Some((words.clone(), format!("{words} is the detector's confidence: how sure it is, not how much of the frame.{many}")));
            }
            let scene = f.measured.scene.as_ref().filter(|s| s.is_current())?;
            let family = match tag {
                "sky" => "sky",
                "flower" => "flower",
                "beach" => "sand",
                _ => return None,
            };
            let share = format!("{:.0}% of frame", (scene.share(family) * 100.0).clamp(0.0, 100.0));
            let tip = format!("{share} is the share of the picture the region model puts in {family}, not a confidence.");
            Some((share, tip))
        };
        let chips: Vec<Chip> = crate::tags::KINDS
            .iter()
            .flat_map(|k| {
                let group = match k.id {
                    "people" | "objects" => "detected",
                    other => other,
                };
                f.tags.of_kind(k).iter().map(move |t| (*k, group, t))
            })
            .map(|(k, group, t)| {
                let by_hand = f.tags.added.contains(t);
                let num = if by_hand { None } else { note(t) };
                let tip = if by_hand {
                    "Added by you".to_string()
                } else {
                    match &num {
                        Some((_, what)) => format!("{} {what}", crate::tags::tip_of(k, t)),
                        None => crate::tags::tip_of(k, t),
                    }
                };
                Chip { tag: t.clone(), group: group.into(), tip, boxes: if matches!(k.id, "people" | "objects") { boxes(t) } else { None }, edit: by_hand.then(|| "add".to_string()), note: num.map(|(n, _)| n) }
            })
            .collect();
        // What the user removed stays at the end of the line, so what they overrode is always in sight.
        let mut chips = chips;
        chips.extend(f.tags.removed.iter().map(|t| {
            let k = crate::tags::kind_of(t);
            let group = match k.id {
                "people" | "objects" => "detected",
                other => other,
            };
            Chip { tag: t.clone(), group: group.into(), tip: "Removed by you; the analysis found it. Click to restore".into(), boxes: None, edit: Some("remove".into()), note: None }
        }));
        let row = Row {
            id: "tags".into(),
            name: "Tags".into(),
            value: (!chips.is_empty()).then_some(Value::Chips(chips)),
            unit: None,
            graded: false,
            grade: None,
            note: None,
        };
        body(vec![row], vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ImageStats, Sharpness};

    /// The tags the Tags card shows, in its order.
    fn tag_names(r: &Report) -> Vec<String> {
        match r.sections.iter().find(|s| s.id == "tags").and_then(|s| s.rows.first()).and_then(|row| row.value.clone()) {
            Some(Value::Chips(c)) => c.into_iter().map(|c| c.tag).collect(),
            _ => vec![],
        }
    }

    /// #517: a detector tag shows its confidence as a whole percent (the best box, with the box count when there are several), a
    /// region tag shows its share of the frame in words that say so, and a tag with no number shows none; the tip says which it is.
    #[test]
    fn a_tag_shows_its_confidence_or_its_share_of_the_frame_and_the_tip_says_which() {
        let mut m = with_subjects(vec![person(0.9, 0.0)], vec![]);
        let bird = |score: f32| crate::subjects::Object { class: "bird".into(), animal: true, rect: Rect { x1: 0.1, y1: 0.2, x2: 0.4, y2: 0.8 }, score };
        m.subjects.as_mut().unwrap().objects = vec![bird(0.92), bird(0.8), bird(0.77)];
        let mut shares = vec![0.0; crate::scene::FAMILIES.len()];
        shares[crate::scene::FAMILIES.iter().position(|(n, _)| *n == "sky").unwrap()] = 0.34;
        m.scene = Some(crate::scene::SceneShares { models: crate::scene::MODELS.to_string(), shares });
        let exif = storylight_ingest::capture::ExifFacts { width: Some(6000), height: Some(4000), ..Default::default() };
        let stored = Stored { exif: Some(exif), ..Default::default() };
        let r = build_report("x", &FrameFacts::from_measured(m, stored, no_models()), &presenters());
        let Some(Value::Chips(c)) = &sec(&r, "tags").rows[0].value else { panic!("chips") };
        let chip = |tag: &str| c.iter().find(|x| x.tag == tag).unwrap_or_else(|| panic!("no {tag} chip in {c:?}"));
        assert_eq!(chip("bird").note.as_deref(), Some("92% \u{d7}3"), "the best of three boxes, with the count");
        assert_eq!(chip("animal").note.as_deref(), Some("92% \u{d7}3"));
        assert_eq!(chip("person").note.as_deref(), Some("90%"), "one box: no count");
        assert_eq!(chip("sky").note.as_deref(), Some("34% of frame"), "a region tag is a share, labelled as one");
        assert!(chip("bird").tip.contains("confidence") && chip("sky").tip.contains("share of the picture") && !chip("sky").tip.contains("confidence in"), "{:?} / {:?}", chip("bird").tip, chip("sky").tip);
        assert_eq!(chip("wide").note, None, "a camera fact has no number");
        let text = r.to_text();
        assert!(text.contains("bird 92% \u{d7}3") && text.contains("sky 34% of frame"), "the MCP text carries the numbers too: {text}");
    }

    /// #677: the Tags card puts the kinds in JW's order on a frame that has all five, and the overlay carries the
    /// objects with their class.
    #[test]
    fn a_frame_with_all_five_kinds_shows_problems_people_objects_look_camera_and_the_overlay_has_the_objects() {
        let stats = ImageStats { luma_mean: 40.0, luma_std: 30.0, chroma_mean: 0.2, ..Default::default() };
        let exif = storylight_ingest::capture::ExifFacts { width: Some(6000), height: Some(4000), ..Default::default() };
        let mut m = with_subjects(vec![person(0.9, 0.0)], vec![]);
        m.subjects.as_mut().unwrap().objects = vec![crate::subjects::Object { class: "dog".into(), animal: true, rect: Rect { x1: 0.1, y1: 0.2, x2: 0.4, y2: 0.8 }, score: 0.87 }];
        let stored = Stored { stats: Some(stats), exif: Some(exif), ..Default::default() };
        let r = build_report("x", &FrameFacts::from_measured(m, stored, no_models()), &presenters());
        assert_eq!(tag_names(&r), ["underexposed", "person", "animal", "dog", "flat", "wide"], "problems, people, objects, look, camera");
        let Some(Value::Chips(c)) = &sec(&r, "tags").rows[0].value else { panic!("chips") };
        let group = |tag: &str| c.iter().find(|x| x.tag == tag).unwrap().group.clone();
        assert_eq!((group("underexposed"), group("person"), group("dog"), group("flat"), group("wide")), ("problems".into(), "detected".into(), "detected".into(), "look".into(), "camera".into()));
        assert_eq!(c.iter().find(|x| x.tag == "dog").unwrap().boxes.as_deref(), Some("dog"));
        assert_eq!(c.iter().find(|x| x.tag == "animal").unwrap().boxes.as_deref(), Some("animal"));
        assert_eq!(c.iter().find(|x| x.tag == "wide").unwrap().boxes, None, "a camera chip shows nothing");
        let o = r.overlay.as_ref().unwrap();
        assert_eq!((o.objects.len(), o.objects[0].class.as_str(), o.objects[0].animal, o.objects[0].label.as_str()), (1, "dog", true, "dog 0.87"));
    }

    fn find<'a>(s: &'a Section, id: &str) -> Option<&'a Row> {
        s.rows.iter().find(|r| r.id == id).or_else(|| s.subsections.iter().find_map(|x| find(x, id)))
    }

    fn all_rows(s: &Section) -> Vec<&Row> {
        s.rows.iter().chain(s.subsections.iter().flat_map(all_rows)).collect()
    }

    fn measured() -> Measured {
        Measured {
            sharp: Some(Sharpness { overall: 50.0, best_region: 500.0 }),
            stats: Some(ImageStats {
                v: crate::STATS_VERSION,
                luma_mean: 118.4,
                luma_std: 50.0,
                luma_spread: 150.0,
                clip_high: 0.02,
                clip_low: 0.005,
                bright_frac: 0.2,
                colourfulness: 40.0,
                r_mean: 140.0,
                g_mean: 120.0,
                b_mean: 100.0,
                ..Default::default()
            }),
            blown: Some(BlownArea { blown: 0.03, near_white: 0.06, largest_blown: 0.02, largest_near_white: 0.04 }),
            ..Default::default()
        }
    }

    /// #370: a frame the models failed on says so, instead of "hasn't been measured yet".
    #[test]
    fn a_frame_the_detectors_failed_on_says_it_failed() {
        let id = "rtdetr@a+yunet@b+rules1";
        let detector_text = |m: Measured| {
            let r = build_report("x.cr3", &FrameFacts::from_measured(m, Stored::default(), Ok(id.to_string())), &presenters());
            match &sec(&r, "subjects").rows.iter().find(|row| row.id == "detector").unwrap().value {
                Some(Value::Text(t)) => t.clone(),
                other => panic!("{other:?}"),
            }
        };
        assert!(detector_text(Measured::default()).contains("hasn't been measured yet"));
        let failed = Measured { subjects_failed: Some(id.into()), ..Default::default() };
        let t = detector_text(failed);
        assert!(t.contains("failed on this frame") && !t.contains("hasn't been measured"), "{t}");
        let other_models = Measured { subjects_failed: Some("rtdetr@c+yunet@b+rules1".into()), ..Default::default() };
        assert!(detector_text(other_models).contains("hasn't been measured yet"), "a failure by other models is not this one's");
    }

    fn report(m: Measured) -> Report {
        build_report("x.cr3", &FrameFacts::from_measured(m, Stored::default(), no_models()), &presenters())
    }

    fn no_models() -> Result<String, String> {
        Err("the model files were not found (test)".into())
    }

    fn sec<'a>(r: &'a Report, id: &str) -> &'a Section {
        r.sections.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("no section {id}"))
    }

    #[test]
    fn the_report_has_every_section_and_every_row_has_a_name_and_a_unit_or_text() {
        let r = report(measured());
        let ids: Vec<_> = r.sections.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["tags", "light", "detail", "colour", "subjects", "shot", "library", "quality"]);
        for s in &r.sections {
            for row in all_rows(s) {
                assert!(!row.name.is_empty() && !row.id.is_empty());
                match &row.value {
                    Some(Value::Num(_)) => assert!(row.unit.is_some(), "{} has a number but no unit", row.id),
                    Some(Value::Text(t)) => assert!(!t.is_empty()),
                    Some(Value::Chips(c)) => assert!(!c.is_empty(), "{} has an empty chip list: a dash is None", row.id),
                    None => {}
                }
            }
        }
        let light = sec(&r, "light");
        let largest = find(light, "blown_largest").unwrap();
        assert_eq!(largest.value, Some(Value::Num(2.0)));
        assert!(largest.note.as_deref().unwrap().contains("embedded preview"));
        assert!(find(light, "near_white").unwrap().grade.is_none(), "ungraded stays a dash");
        assert!(find(light, "exposure_score").unwrap().grade.is_some());
    }

    #[test]
    fn a_missing_measurement_is_a_dash_not_a_crash() {
        let r = report(Measured::default());
        assert_eq!(r.sections.len(), 8);
        for s in r.sections.iter().filter(|s| s.id != "library") {
            for row in all_rows(s).into_iter().filter(|r| r.id != "detector") {
                assert!(row.value.is_none() && row.grade.is_none(), "{} should be a dash", row.id);
            }
        }
    }

    /// #678: in every section and subsection of a fully measured frame, no ungraded row comes before a graded one
    /// (no presenter documents an override), and the order inside each block is the presenter's.
    #[test]
    fn graded_rows_come_first_in_every_section_and_subsection() {
        fn check(s: &Section, frame: &str) {
            let first_ungraded = s.rows.iter().position(|r| !r.graded);
            if let Some(i) = first_ungraded {
                assert!(s.rows[i..].iter().all(|r| !r.graded), "{frame}: {} has a graded row after an ungraded one: {:?}", s.id, s.rows.iter().map(|r| (r.id.as_str(), r.graded)).collect::<Vec<_>>());
            }
            for sub in &s.subsections {
                check(sub, frame);
            }
        }
        let with_people = with_subjects(vec![person(0.9, 0.0)], vec![]);
        for (name, m) in [("plain", measured()), ("with a person", with_people)] {
            let r = report(m);
            for s in &r.sections {
                check(s, name);
            }
        }
        // and the split is stable: Light's graded rows keep their relative order
        let r = report(measured());
        let light: Vec<&str> = sec(&r, "light").rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(light.first().copied(), Some("exposure_score"), "{light:?}");
    }

    /// #678: whether a measure is graded is the row's own property. A graded measure that could not be measured
    /// keeps `graded` with no grade (the view shows a dash); a measure nothing grades is not graded.
    #[test]
    fn a_graded_measure_that_could_not_be_measured_stays_graded_with_no_grade() {
        let r = report(Measured::default());
        let light = sec(&r, "light");
        let largest = find(light, "blown_largest").unwrap();
        assert!(largest.graded && largest.grade.is_none() && largest.value.is_none(), "{largest:?}");
        let exposure = find(light, "exposure_score").unwrap();
        assert!(exposure.graded && exposure.grade.is_none());
        let near_white = find(light, "near_white").unwrap();
        assert!(!near_white.graded && near_white.grade.is_none(), "nothing grades near-white: {near_white:?}");
        let r = report(measured());
        assert!(find(sec(&r, "light"), "exposure_score").unwrap().graded);
        let json = serde_json::to_value(&r).unwrap();
        assert!(json["sections"][1]["rows"][0]["graded"].is_boolean(), "the view reads the flag: {json}");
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
            find(sec(&report(m), "light"), "blown_largest").unwrap().grade.unwrap()
        };
        assert_eq!(g(0.0), 4.0);
        assert!(g(0.005) > g(0.02) && g(0.02) > g(0.04));
        assert_eq!(g(0.2), 0.0);
    }

    #[test]
    fn blown_area_counts_toward_acceptability_and_rank_only_once_measured() {
        let q = |r: &Report| (find(sec(r, "quality"), "rank").unwrap().value.clone(), find(sec(r, "quality"), "acceptability").unwrap().value.clone());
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
        assert!(sec(&r, "quality").rows.iter().any(|row| row.id == "issue_blown"), "the issue is named");
    }

    /// With a raw count, the Highlights blown rows and the grades come from the raw,
    /// say so, and keep the preview's numbers ungraded beside them.
    #[test]
    fn the_raw_is_shown_and_graded_when_present_and_the_preview_is_kept_ungraded() {
        let mut m = measured();
        m.blown = Some(BlownArea { blown: 0.2, near_white: 0.3, largest_blown: 0.15, largest_near_white: 0.2 });
        let preview_only = report(m.clone());
        let clip = crate::RawClip { r: 0.01, g1: 0.02, g2: 0.02, b: 0.005, all: 0.004, any: 0.03, largest_all: 0.001, largest_any: 0.01, ..Default::default() };
        m.raw_blown = Some(crate::rawcheck::RawBlown::Measured { clip });
        let r = report(m);
        let light = sec(&r, "light");
        let largest = find(light, "blown_largest").unwrap();
        assert_eq!(largest.name, "Largest blown region (raw)");
        assert_eq!(largest.value, Some(Value::Num(0.1)));
        assert_eq!(largest.grade, Some(4.0));
        assert!(matches!(&find(light, "blown_source").unwrap().value, Some(Value::Text(t)) if t.starts_with("raw (measured")));
        let p = find(light, "preview_blown_largest").unwrap();
        assert_eq!((p.value.clone(), p.grade), (Some(Value::Num(15.0)), None));
        for id in ["raw_r", "raw_g1", "raw_g2", "raw_b", "raw_any", "raw_any_largest"] {
            assert!(find(light, id).unwrap().value.is_some(), "{id}");
        }
        let acc = |r: &Report| find(sec(r, "quality"), "acceptability").unwrap().value.clone();
        assert_eq!(acc(&preview_only), Some(Value::Num(0.0)), "the preview alone says F");
        assert_ne!(acc(&r), Some(Value::Num(0.0)), "the raw has headroom: no longer an F");
        assert!(!sec(&r, "quality").rows.iter().any(|row| row.id == "issue_blown"));
    }

    #[test]
    fn an_inferred_raw_value_is_named_as_inferred_with_its_source_frame() {
        let mut m = measured();
        m.raw_blown = Some(crate::rawcheck::RawBlown::InferredClean { from: "_T1A0007.CR3".into(), clip: crate::RawClip::default() });
        let r = report(m);
        let light = sec(&r, "light");
        let largest = find(light, "blown_largest").unwrap();
        assert_eq!(largest.name, "Largest blown region (inferred from _T1A0007.CR3)");
        assert!(largest.note.as_deref().unwrap().starts_with("The biggest") && largest.note.as_deref().unwrap().contains("Not measured on this frame"));
        assert!(find(light, "raw_r").is_none(), "no per-channel counts: this frame's raw was not counted");
        assert!(matches!(&find(light, "blown_source").unwrap().value, Some(Value::Text(t)) if t.contains("inferred from _T1A0007.CR3")));
    }

    fn person(score: f32, blown: f32) -> crate::subjects::Person {
        crate::subjects::Person {
            rect: Rect { x1: 0.3, y1: 0.1, x2: 0.6, y2: 0.95 },
            score,
            blown: Some(BlownArea { blown, near_white: blown, largest_blown: blown, largest_near_white: blown }),
        }
    }

    fn face(luma: f32) -> crate::subjects::Face {
        crate::subjects::Face {
            rect: Rect { x1: 0.4, y1: 0.15, x2: 0.48, y2: 0.27 },
            score: 0.9,
            landmarks: Some([(0.42, 0.19), (0.46, 0.19), (0.44, 0.22), (0.425, 0.25), (0.455, 0.25)]),
            tiled: false,
            px: (650, 650),
            luma: Some(luma),
            vs_rest_ev: Some(0.0),
            spread_ev: Some(2.0),
            left_right_ev: Some(0.1),
            top_bottom_ev: Some(-0.2),
            clip_any: None,
            sharp: Some(200.0),
            eyes: None,
        }
    }

    fn with_subjects(persons: Vec<crate::subjects::Person>, faces: Vec<crate::subjects::Face>) -> Measured {
        let mut m = measured();
        m.subjects = Some(Subjects { models: "test-models".into(), provider: "cpu".into(), preview_px: (8192, 5464), persons, faces, tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 });
        m
    }

    fn ids(r: &Report) -> Vec<&str> {
        r.sections.iter().map(|s| s.id.as_str()).collect()
    }

    /// #640: the report lists each object with its confidence, so a reader can judge a tag.
    #[test]
    fn the_report_lists_each_object_with_its_confidence() {
        let mut m = with_subjects(vec![], vec![]);
        m.subjects.as_mut().unwrap().objects = vec![
            crate::subjects::Object { class: "bird".into(), animal: true, rect: crate::subjects::Rect { x1: 0.1, y1: 0.1, x2: 0.4, y2: 0.5 }, score: 0.82 },
            crate::subjects::Object { class: "dog".into(), animal: true, rect: crate::subjects::Rect { x1: 0.5, y1: 0.5, x2: 0.7, y2: 0.7 }, score: 0.53 },
        ];
        let r = report(m);
        let text = match &find(sec(&r, "subjects"), "objects").unwrap().value {
            Some(Value::Text(t)) => t.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(text, "bird 0.82 (12% of frame); dog 0.53 (4% of frame)");
        let none = report(with_subjects(vec![], vec![]));
        assert_eq!(find(sec(&none, "subjects"), "objects").unwrap().value, Some(Value::Text("none".into())));
    }

    /// A record made with the face model alone: people are a dash (not looked
    /// for, not "0"), no people tag, the face and its eyes are still reported,
    /// and closed eyes are an issue.
    #[test]
    fn a_face_only_record_shows_faces_and_eyes_and_no_people() {
        let mut f = face(140.0);
        f.eyes = Some(crate::subjects::Eyes { mesh_face: 0.99, blink: [0.8, 0.75], look_down: [0.9, 0.9], aspect: [0.03, 0.04], pitch: Some(2.0), expression: None, look: None, eye_sharp: None });
        let mut m = with_subjects(vec![], vec![f]);
        m.subjects.as_mut().unwrap().persons_searched = false;
        let r = report(m);
        assert_eq!(find(sec(&r, "subjects"), "people").unwrap().value, None);
        assert_eq!(tag_names(&r), ["face"]);
        let face = sec(&r, "face");
        assert_eq!(find(face, "face1_eyes").unwrap().value, Some(Value::Num(0.8)));
        assert_eq!(find(face, "face1_eyes").unwrap().grade, Some(0.0));
        assert!(matches!(&find(face, "face1_eye_detail").unwrap().value, Some(Value::Text(t)) if t.ends_with("head pitch +2 deg")));
        assert!(find(face, "face1_sharp_rank").unwrap().grade.is_some(), "the judged face's rank sharpness is graded");
        assert!(find(sec(&r, "quality"), "issue_eyes-closed").is_some());
        let det = find(sec(&r, "subjects"), "detector").unwrap().value.clone();
        assert!(matches!(&det, Some(Value::Text(t)) if !t.contains("RT-DETR")), "{det:?}");
    }

    /// #788 F3: the eye sharpness shows as a row, with its share of the face's own number; a record without it shows a dash.
    #[test]
    fn eye_sharpness_shows_as_a_row() {
        let mut f = face(140.0);
        f.eyes = Some(crate::subjects::Eyes { mesh_face: 0.99, blink: [0.05; 2], look_down: [0.0; 2], aspect: [0.3; 2], pitch: Some(0.0), expression: None, look: None, eye_sharp: Some([400.0, 350.0]) });
        let r = report(with_subjects(vec![], vec![f.clone()]));
        assert!(matches!(&find(sec(&r, "face"), "face1_eye_sharp").unwrap().value, Some(Value::Text(t)) if t.starts_with("400 / 350")), "{:?}", find(sec(&r, "face"), "face1_eye_sharp").unwrap().value);
        f.eyes.as_mut().unwrap().eye_sharp = None;
        let r = report(with_subjects(vec![], vec![f]));
        assert_eq!(find(sec(&r, "face"), "face1_eye_sharp").unwrap().value, None);
    }

    /// #788 F1/F2: a face whose eyes carry expression and gaze numbers shows them as words, tags the frame, and a record
    /// made before they were measured shows a dash and adds no tag.
    #[test]
    fn expression_and_gaze_show_as_rows_and_tags() {
        use crate::expression::Expression;
        let eyes = |x, g| Some(crate::subjects::Eyes { mesh_face: 0.99, blink: [0.05, 0.05], look_down: [0.0; 2], aspect: [0.3; 2], pitch: Some(0.0), expression: x, look: g, eye_sharp: None });
        let mut f = face(140.0);
        f.eyes = eyes(Some(Expression { smile: [0.8, 0.8], mouth_open: 0.5, squint: [0.0; 2], brows: [0.0; 3] }), Some(crate::expression::test_look(0.0, 0.0, 0.0)));
        let r = report(with_subjects(vec![], vec![f]));
        let face_sec = sec(&r, "face");
        assert!(matches!(&find(face_sec, "face1_expression").unwrap().value, Some(Value::Text(t)) if t.starts_with("smiling: smile 0.80 / 0.80, jaw open 0.50")), "{:?}", find(face_sec, "face1_expression").unwrap().value);
        assert!(matches!(&find(face_sec, "face1_gaze").unwrap().value, Some(Value::Text(t)) if t.starts_with("+0 across, +0 down")));
        let tags = tag_names(&r);
        assert!(tags.contains(&"smiling".to_string()) && !tags.contains(&"laughing".to_string()) && !tags.contains(&"looking-at-camera".to_string()), "{tags:?}");

        let mut old = face(140.0);
        old.eyes = eyes(None, None);
        let r = report(with_subjects(vec![], vec![old]));
        assert_eq!(find(sec(&r, "face"), "face1_expression").unwrap().value, None);
        assert_eq!(find(sec(&r, "face"), "face1_gaze").unwrap().value, None);
        assert!(!tag_names(&r).contains(&"smiling".to_string()));
    }

    #[test]
    fn person_and_face_sections_appear_only_when_detected() {
        let none = report(measured());
        assert!(!ids(&none).contains(&"person") && !ids(&none).contains(&"face"), "{:?}", ids(&none));
        assert!(none.overlay.is_none(), "nothing measured, nothing to draw");

        let nobody = report(with_subjects(vec![], vec![]));
        assert!(!ids(&nobody).contains(&"person") && !ids(&nobody).contains(&"face"));
        assert_eq!(find(sec(&nobody, "subjects"), "people").unwrap().value, Some(Value::Num(0.0)));
        assert_eq!(tag_names(&nobody), ["no-people"]);

        let body_only = report(with_subjects(vec![person(0.9, 0.0)], vec![]));
        assert!(ids(&body_only).contains(&"person") && !ids(&body_only).contains(&"face"), "{:?}", ids(&body_only));

        let both = report(with_subjects(vec![person(0.9, 0.0), person(0.6, 0.0)], vec![face(140.0)]));
        let order = ids(&both);
        let at = |id: &str| order.iter().position(|s| *s == id).unwrap();
        assert!(at("subjects") < at("person") && at("person") < at("face") && at("face") < at("shot"), "{order:?}");
        let p = sec(&both, "person");
        assert_eq!(p.subsections.len(), 2);
        assert_eq!(p.subsections[0].title, "Person 1 (judged)");
        assert_eq!(find(p, "person1_score").unwrap().value, Some(Value::Num(0.9)));
        let f = sec(&both, "face");
        for id in ["face1_luma", "face1_vs_rest", "face1_spread", "face1_left_right", "face1_top_bottom", "face1_sharp", "face1_landmarks", "face1_px"] {
            assert!(find(f, id).and_then(|r| r.value.clone()).is_some(), "{id} has a value");
        }
        assert_eq!(find(f, "face1_luma").unwrap().unit.as_deref(), Some("of 255"));
        assert_eq!(find(f, "face1_vs_rest").unwrap().unit.as_deref(), Some("stops"));
        assert_eq!(tag_names(&both), ["person", "people", "face"]);
        let o = both.overlay.as_ref().unwrap();
        assert_eq!((o.persons.len(), o.faces.len(), o.faces[0].landmarks.len()), (2, 1, 5));
        assert_eq!(o.faces[0].label, "Face 1");
    }

    #[test]
    fn without_the_models_the_rows_say_why_and_nothing_is_penalised() {
        let r = report(measured());
        let det = find(sec(&r, "subjects"), "detector").unwrap();
        assert!(matches!(&det.value, Some(Value::Text(t)) if t.starts_with("detector not available") && t.contains("not found")), "{det:?}");
        assert!(find(sec(&r, "subjects"), "people").unwrap().value.is_none(), "unmeasured is a dash, not zero people");
        let q = |r: &Report| (find(sec(r, "quality"), "rank").unwrap().value.clone(), find(sec(r, "quality"), "acceptability").unwrap().value.clone());
        assert_eq!(q(&r), q(&report(with_subjects(vec![], vec![]))), "no detector scores the same as a frame with nobody in it");
    }

    #[test]
    fn a_dark_face_and_a_blown_dress_are_named_issues_and_lower_the_rank() {
        let num = |v: Option<Value>| match v { Some(Value::Num(n)) => n, v => panic!("{v:?}") };
        let q = |m: Measured| {
            let r = report(m);
            let quality = sec(&r, "quality").clone();
            (num(find(&quality, "rank").unwrap().value.clone()), num(find(&quality, "acceptability").unwrap().value.clone()), quality)
        };
        let (clean_rank, clean_acc, _) = q(with_subjects(vec![person(0.9, 0.0)], vec![face(140.0)]));
        let (dark_rank, dark_acc, dark) = q(with_subjects(vec![person(0.9, 0.0)], vec![face(25.0)]));
        assert!(dark.rows.iter().any(|r| r.id == "issue_face-dark"), "named: {:?}", dark.rows.iter().map(|r| &r.id).collect::<Vec<_>>());
        assert!(dark_acc < clean_acc && dark_rank < clean_rank, "{dark_acc} {clean_acc} {dark_rank} {clean_rank}");
        let (dress_rank, dress_acc, dress) = q(with_subjects(vec![person(0.9, 0.3)], vec![face(140.0)]));
        assert!(dress.rows.iter().any(|r| r.id == "issue_subject-blown"));
        assert!(dress_acc < clean_acc && dress_rank < clean_rank);
        // A person with no face found: no face issue, and no penalty for it.
        // It ranks on the whole frame's sharpness, as a frame with no
        // detections does (a judged face ranks on its own sharpness instead).
        let (no_face_rank, no_face_acc, no_face) = q(with_subjects(vec![person(0.9, 0.0)], vec![]));
        assert!(!no_face.rows.iter().any(|r| r.id.starts_with("issue_face")));
        assert_eq!(no_face_acc, clean_acc);
        assert_eq!(no_face_rank, q(measured()).0);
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
        let r = build_report("x", &FrameFacts::from_measured(measured(), stored, no_models()), &presenters());
        let get = |sec: &str, id: &str| find(r.sections.iter().find(|s| s.id == sec).unwrap(), id).unwrap().clone();
        assert_eq!(get("shot", "camera").value, Some(Value::Text("Canon EOS R5".into())));
        assert_eq!(get("shot", "iso").value, Some(Value::Num(3200.0)));
        assert_eq!(get("shot", "orientation").value, Some(Value::Text("landscape".into())));
        assert_eq!(get("shot", "megapixels").value, Some(Value::Num(44.8)));
        assert_eq!(tag_names(&r), ["wide", "wide-angle", "low-light", "action"]);
        assert_eq!(get("library", "flag").value, Some(Value::Text("pick".into())));
        assert_eq!(get("library", "label").value, Some(Value::Text("Keeper".into())));
    }

    #[test]
    fn the_text_form_lists_every_row_with_its_value_unit_and_grade() {
        let t = report(measured()).to_text();
        assert!(t.contains("Largest blown region (preview): 2 % of frame  (grade "), "{t}");
        assert!(t.contains("Brightness: 118.4 of 255  (grade "), "{t}");
        assert!(!t.contains("512 px)"), "no second brightness measurement: {t}");
        assert!(t.contains("Light") && t.contains("Details") && t.contains("Quality summary"));
    }

    #[test]
    fn the_report_serialises_with_numbers_and_text_as_plain_values() {
        let j = serde_json::to_value(report(measured())).unwrap();
        let light = j["sections"][1]["rows"].as_array().unwrap().iter().find(|r| r["id"] == "blown_largest").unwrap();
        assert!(light["value"].is_number());
        assert_eq!(j["sections"][1]["id"], "light");
        assert_eq!(j["sections"][0]["id"], "tags");
        let tags = &j["sections"][0]["rows"][0];
        assert!(tags["value"].is_null(), "no stored stats in the catalog, so no look or problem tags: {tags}");
        assert_eq!(j["sections"][0]["chips"], true, "the Tags card is marked chips-only for the view");
        assert_eq!(j["sections"][1]["chips"], false);
        let stored = Stored { stats: measured().stats, ..Default::default() };
        let j = serde_json::to_value(build_report("x", &FrameFacts::from_measured(measured(), stored, no_models()), &presenters())).unwrap();
        let chips = j["sections"][0]["rows"][0]["value"].as_array().unwrap().clone();
        let names: Vec<&str> = chips.iter().map(|c| c["tag"].as_str().unwrap()).collect();
        assert_eq!(names, ["muted", "warm-cast"], "a chip list is a plain array of tags");
        assert!(chips.iter().all(|c| c["group"] == "look" && c["tip"].as_str().unwrap().contains("preview") && c["boxes"].is_null()), "{chips:?}");
    }

    /// The Tags section is one line of chips, in the order problems, people and faces, objects, look, camera facts, each
    /// with its group and tooltip; no other section repeats a tag (#677).
    #[test]
    fn the_tags_section_is_one_line_of_chips_in_kind_order_and_no_other_section_repeats_a_tag() {
        let r = report(with_subjects(vec![person(0.9, 0.0)], vec![]));
        let t = sec(&r, "tags");
        assert!(t.chips && t.rows.len() == 1 && t.rows[0].id == "tags");
        assert_eq!(tag_names(&r), ["person"]);
        let Some(Value::Chips(c)) = &t.rows[0].value else { panic!("chips") };
        assert_eq!((c[0].group.as_str(), c[0].boxes.as_deref()), ("detected", Some("person")), "a person chip shows the person boxes");
        assert!(c[0].tip.contains("Click"), "{}", c[0].tip);
        for s in r.sections.iter().filter(|s| s.id != "tags") {
            for row in all_rows(s) {
                assert!(!row.id.contains("tags") && !row.name.to_lowercase().contains("tags"), "{} repeats tags in {}", row.id, s.id);
            }
        }
    }

    /// #679: Light and Tone are one section. Light's main rows are one per idea, in the order the view shows them; every
    /// measure either section had appears exactly once in the report (main, Details or Colour), and the Details
    /// subsection starts collapsed.
    #[test]
    fn light_is_one_section_with_six_main_rows_and_a_collapsed_details() {
        let mut m = measured();
        m.raw_blown = Some(crate::rawcheck::RawBlown::Measured { clip: crate::RawClip::default() });
        let r = report(m);
        assert!(r.sections.iter().all(|s| s.id != "tone"), "no Tone section any more");
        let light = sec(&r, "light");
        let main: Vec<_> = light.rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(main, ["exposure_score", "brightness", "blown", "blown_largest", "shadows_clipped", "contrast", "bright_area", "dark_area"], "the six graded rows, then the ungraded two (#678)");
        assert_eq!(light.subsections.len(), 1);
        let details = &light.subsections[0];
        assert_eq!((details.id.as_str(), details.title.as_str(), details.collapsed), ("light-details", "Details", true));
        assert!(!light.collapsed, "only Details starts collapsed");
        // every old measure once, wherever it went
        let all = all_rows(light);
        for id in [
            "exposure_score", "brightness", "blown", "blown_largest", "shadows_clipped", "contrast", "bright_area", "dark_area", "blown_source", "raw_any",
            "raw_any_largest", "raw_r", "raw_g1", "raw_g2", "raw_b", "preview_blown_largest", "preview_blown", "near_white_largest", "near_white", "hi_clip_thumb",
            "brightness_std", "corner_dark",
        ] {
            assert_eq!(all.iter().filter(|r| r.id == id).count(), 1, "{id}");
            if !main.contains(&id) {
                assert!(details.rows.iter().any(|r| r.id == id), "{id} belongs under Details");
            }
        }
        let everywhere: Vec<_> = r.sections.iter().flat_map(|s| all_rows(s)).collect();
        assert!(everywhere.iter().filter(|r| r.id == "colourfulness").count() == 1 && find(sec(&r, "colour"), "colourfulness").is_some(), "Colourfulness is in Colour");
        assert!(everywhere.iter().all(|r| !r.id.starts_with("tone_")), "no row keeps a tone_ id");
        // one "Highlights" row, not two
        assert_eq!(everywhere.iter().filter(|r| r.name.starts_with("Highlights")).count(), 1);
    }

    /// #689: how dark the corners are has a row under Light > Details, in percent, ungraded, saying what tags it.
    #[test]
    fn the_corner_darkness_has_its_own_row_under_details() {
        let mut m = measured();
        let num = |r: &Row| match &r.value {
            Some(Value::Num(n)) => *n,
            v => panic!("{v:?}"),
        };
        let row_of = |m: Measured| {
            let r = report(m);
            let light = sec(&r, "light");
            let row = light.subsections[0].rows.iter().find(|r| r.id == "corner_dark").expect("a Dark corners row under Details").clone();
            row
        };
        let plain = row_of(m.clone());
        assert_eq!(plain.name, "Dark corners");
        assert_eq!(num(&plain), 0.0, "corners no darker than the picture inside them");
        assert!(!plain.graded, "not graded");
        m.stats.as_mut().unwrap().corner_dark = 0.93;
        let dark = row_of(m);
        assert_eq!(num(&dark), 93.0);
        assert_eq!(dark.unit.as_deref(), Some("% darker"));
        let note = dark.note.as_deref().unwrap_or("");
        assert!(note.contains("dark-corners") && note.contains("75%"), "it says what tags it: {note}");
    }

    /// #679: the same grades from the same measures as when they were two sections, and the rank's sub-scores are
    /// those grades over four.
    #[test]
    fn the_merge_changes_no_grade() {
        let r = report(measured());
        let light = sec(&r, "light");
        let get = |id: &str| find(light, id).unwrap().clone();
        let num = |r: &Row| match &r.value {
            Some(Value::Num(n)) => *n,
            v => panic!("{v:?}"),
        };
        assert_eq!((num(&get("hi_clip_thumb")), get("hi_clip_thumb").unit.as_deref()), (2.0, Some("% of frame")));
        assert_eq!((num(&get("shadows_clipped")), get("shadows_clipped").unit.as_deref()), (0.5, Some("% of frame")));
        assert_eq!((num(&get("brightness")), get("brightness").unit.as_deref()), (118.4, Some("of 255")));
        assert_eq!((num(&get("contrast")), get("contrast").unit.as_deref()), (150.0, Some("of 255")));
        assert_eq!((num(&get("brightness_std")), num(&get("bright_area")), num(&get("dark_area"))), (50.0, 20.0, 0.0));
        for id in ["brightness_std", "bright_area", "dark_area"] {
            assert_eq!(get(id).grade, None, "{id} feeds a tag, not a grade");
        }
        let exposure = crate::rubric::tone::Exposure.judge(0.02, 0.005, 118.4).get();
        for id in ["hi_clip_thumb", "shadows_clipped", "brightness"] {
            assert_eq!(get(id).grade, Some(exposure), "{id} feeds the exposure grade");
        }
        assert_eq!(get("contrast").grade, Some(ContrastRubric.judge(150.0).get()));
        let colourfulness = find(sec(&r, "colour"), "colourfulness").unwrap().clone();
        assert_eq!((num(&colourfulness), colourfulness.unit.as_deref()), (40.0, Some("index")));
        assert_eq!(colourfulness.grade, Some(2.0), "colourfulness 40 of the 80 that earns a 4");
        let sub = FrameFacts::from_measured(measured(), Stored::default(), no_models()).sub.unwrap();
        assert_eq!((sub.2 * 4.0, sub.3 * 4.0), (get("contrast").grade.unwrap(), colourfulness.grade.unwrap()));
        assert_eq!(sec(&r, "colour").rows[0].id, "colourfulness", "its grade puts it first in Colour (#678)");
    }

    /// Each value is shown once: the contrast and colour sub-scores are the
    /// Tone grades, so they have no rows of their own, and no two rows in the
    /// light, tone, detail and colour sections share a name.
    #[test]
    fn no_tone_value_is_shown_twice() {
        let r = report(measured());
        for gone in ["contrast_score", "colour_score"] {
            assert!(r.sections.iter().all(|s| find(s, gone).is_none()), "{gone} repeats a Tone grade");
        }
        // The develop-state rows Light showed from the 512 px stats image are
        // the Tone rows now.
        for gone in ["luma_mean", "luma_std", "clip_low", "dark_frac", "bright_frac"] {
            assert!(r.sections.iter().all(|s| find(s, gone).is_none()), "{gone} repeats a Tone value");
        }
        let mut names = std::collections::HashSet::new();
        for s in r.sections.iter().filter(|s| ["light", "detail", "colour"].contains(&s.id.as_str())) {
            for row in all_rows(s) {
                assert!(names.insert(row.name.clone()), "{} appears twice", row.name);
            }
        }
    }

    /// A record from before the one measurement (512 px stats, stored scores)
    /// has no current Light or Colour thumbnail numbers to show (dashes, never the old
    /// image's), but the rank still reads its stored scores.
    #[test]
    fn an_old_record_shows_dashes_for_the_thumbnail_rows_and_still_ranks_from_its_scores() {
        let mut m = measured();
        m.stats = Some(ImageStats { v: 0, ..m.stats.unwrap() });
        m.tone = Some((0.75, 0.5, 0.25));
        // No blown area, so nothing caps the exposure sub-score.
        m.blown = None;
        let r = report(m);
        let light = sec(&r, "light");
        for id in ["brightness", "shadows_clipped", "contrast", "bright_area", "dark_area", "hi_clip_thumb", "brightness_std"] {
            let row = find(light, id).unwrap();
            assert!(row.value.is_none() && row.grade.is_none(), "{id}");
        }
        assert!(sec(&r, "colour").rows.iter().all(|row| row.value.is_none()));
        assert_eq!(find(sec(&r, "light"), "exposure_score").unwrap().value, Some(Value::Num(0.75)));
    }
}

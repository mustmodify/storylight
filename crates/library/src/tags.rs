//! A frame's search tags, by kind.
//!
//! Every tag Storylight gives a frame comes from one of four sources, each
//! derived on read from something already stored (no tag is stored itself):
//!
//! - camera facts: [`storylight_ingest::capture::tags_from_exif`] on the EXIF
//!   the index pass stored in the catalog;
//! - develop state: [`crate::tags_from_stats`] on the image stats the stats
//!   pass stored in the catalog;
//! - people and faces: [`crate::subjects::tags_of`] on the detections in the
//!   frame's analysis record;
//! - objects and animals: [`crate::subjects::object_tags_of`] on the same
//!   record.
//!
//! [`FrameTags::of`] is the one place they are put together. Search
//! (`photo_search` and the frame listings in the app's MCP server) reaches it
//! through [`FrameTags::stored`], and the Analysis report's Tags section
//! (`crate::presenter`) calls it with the same stored inputs, so the two can't
//! disagree about a frame.

use std::path::Path;

use storylight_ingest::capture::ExifFacts;

use crate::subjects::Subjects;
use crate::ImageStats;

/// One kind of tag, as the Analysis report names it.
pub struct TagKind {
    pub id: &'static str,
    pub title: &'static str,
    /// Where the kind comes from and what its tags mean.
    pub note: &'static str,
}

pub const CAMERA: TagKind = TagKind {
    id: "camera",
    title: "Camera facts",
    note: "From the camera facts read from the file's header when the collection was indexed: wide or tall (shape), wide-angle (24 mm or less) or telephoto (135 mm or more), low-light (ISO 3200 or more), long-exposure (1 s or longer) or action (1/1000 s or faster), daylight (06-18 h) or night (21-05 h).",
};

/// The develop-state tags that are problems: the rest of that vocabulary describes a look, often on purpose (#677).
pub const PROBLEM_TAGS: [&str; 5] = ["underexposed", "overexposed", "blown-highlights", "crushed-blacks", "dark-corners"];

pub const PROBLEMS: TagKind = TagKind {
    id: "problems",
    title: "Problems",
    note: "From the image-stats pass's measures of the camera's embedded preview, as stored in the catalog (not of the edit): underexposed (mean brightness below 60 of 255) or overexposed (above 195), blown-highlights (5% of the frame at pure white), crushed-blacks (5% at pure black) and dark-corners (both corners of a side more than 75% darker than the picture just inside them: a filter, hood or holder in the way).",
};

pub const LOOK: TagKind = TagKind {
    id: "look",
    title: "Look",
    note: "From the same measures of the camera's embedded preview (not of the edit): flat or high-contrast, low-key or high-key, muted or vivid, warm-cast or cool-cast. Often on purpose, so never a problem by itself.",
};

pub const PEOPLE: TagKind = TagKind {
    id: "people",
    title: "People and faces",
    note: "From the person and face detectors' stored record for the frame: person (one or more people), people (two or more), face (a face found), no-people (the detectors ran and found nobody). A dash until they have measured the frame, or when the models aren't installed.",
};

pub const OBJECTS: TagKind = TagKind {
    id: "objects",
    title: "Objects and animals",
    note: "From the same detector run as the people: an animal gets animal and its kind (bird, cat, dog, horse, sheep, cow, elephant, bear, zebra, giraffe); other things get just their name (bicycle, car, motorbike, aeroplane, train, truck, boat, tie, frisbee, skis, snowboard, sports-ball, kite, skateboard, surfboard, wine-glass, book). A dash until the detector has measured the frame, or when the person model isn't installed.",
};

/// Every kind, in the order the Tags card lists them (JW, #677): problems first (red), then what the detectors found,
/// people and faces and then objects and animals (blue), then the look (teal), then the camera facts (grey).
pub const KINDS: [&TagKind; 5] = [&PROBLEMS, &PEOPLE, &OBJECTS, &LOOK, &CAMERA];

/// A frame's tags, by kind. Each list is in its source's stable order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameTags {
    pub camera: Vec<String>,
    pub problems: Vec<String>,
    pub look: Vec<String>,
    pub people: Vec<String>,
    pub objects: Vec<String>,
}

impl FrameTags {
    /// The tags these inputs give. A missing input gives no tags of its kind.
    pub fn of(exif: Option<&ExifFacts>, stats: Option<&ImageStats>, subjects: Option<&Subjects>) -> FrameTags {
        let (problems, look): (Vec<String>, Vec<String>) =
            stats.map(crate::tags_from_stats).unwrap_or_default().into_iter().partition(|t| PROBLEM_TAGS.contains(&t.as_str()));
        FrameTags {
            camera: exif.map(storylight_ingest::capture::tags_from_exif).unwrap_or_default(),
            problems,
            look,
            people: subjects.map(crate::subjects::tags_of).unwrap_or_default(),
            objects: subjects.map(crate::subjects::object_tags_of).unwrap_or_default(),
        }
    }

    /// The tags of the frame at `path` from what is stored about it: the
    /// catalog's EXIF and stats blobs (as JSON, as the catalog holds them) and
    /// the frame's analysis record. Reads, never decodes. What search uses.
    pub fn stored(path: &str, exif_json: Option<&str>, stats_json: Option<&str>) -> FrameTags {
        let exif = exif_json.and_then(|j| serde_json::from_str::<ExifFacts>(j).ok());
        let stats = stats_json.and_then(|j| serde_json::from_str::<ImageStats>(j).ok());
        let subjects = crate::analysis::stored(Path::new(path)).and_then(|m| m.subjects);
        FrameTags::of(exif.as_ref(), stats.as_ref(), subjects.as_ref())
    }

    /// The tags of one kind.
    pub fn of_kind(&self, kind: &TagKind) -> &[String] {
        match kind.id {
            "camera" => &self.camera,
            "problems" => &self.problems,
            "look" => &self.look,
            "objects" => &self.objects,
            _ => &self.people,
        }
    }

    /// Every tag, in the order of [`KINDS`]: problems, people and faces, objects, look, camera facts.
    pub fn all(&self) -> Vec<String> {
        KINDS.iter().flat_map(|k| self.of_kind(k).iter().cloned()).collect()
    }
}

/// What a tag means and how it was measured, for its chip's tooltip. `kind` is the tag's kind; a tag the vocabulary does
/// not know (a detector class: dog, wine-glass) gets its kind's own words.
pub fn tip_of(kind: &TagKind, tag: &str) -> String {
    let preview = "measured on the camera's embedded preview, not on your edit";
    let words: Option<String> = match tag {
        "underexposed" => Some(format!("Underexposed: mean brightness below 60 of 255, {preview}.")),
        "overexposed" => Some(format!("Overexposed: mean brightness above 195 of 255, {preview}.")),
        "blown-highlights" => Some(format!("Blown highlights: 5% or more of the frame is pure white, {preview}.")),
        "crushed-blacks" => Some(format!("Crushed blacks: 5% or more of the frame is pure black, {preview}.")),
        "dark-corners" => Some(format!("Corners much darker than the lens explains: a filter, hood or holder in the way, {preview}.")),
        "flat" => Some(format!("Flat: little contrast (brightness spread below 40), {preview}.")),
        "high-contrast" => Some(format!("High contrast: brightness spread above 75, {preview}.")),
        "low-key" => Some(format!("Low-key: more than 60% of the frame is dark, {preview}.")),
        "high-key" => Some(format!("High-key: more than 60% of the frame is bright, {preview}.")),
        "muted" => Some(format!("Muted: mean saturation below 10%, {preview}.")),
        "vivid" => Some(format!("Vivid: mean saturation above 35%, {preview}.")),
        "warm-cast" => Some(format!("Warm cast: red runs more than 25 above blue on average, {preview}.")),
        "cool-cast" => Some(format!("Cool cast: blue runs more than 25 above red on average, {preview}.")),
        "person" => Some("Person: the person detector found at least one (or a face with no person box). Click to show the boxes.".into()),
        "people" => Some("People: the person detector found two or more. Click to show the boxes.".into()),
        "face" => Some("Face: the face detector found at least one. Click to show the boxes and landmarks.".into()),
        "no-people" => Some("No people: the detectors ran and found nobody.".into()),
        "animal" => Some("Animal: the object detector found an animal. Click to show the boxes.".into()),
        "wide" => Some("Wide: the photo is as wide as tall or wider.".into()),
        "tall" => Some("Tall: the photo is taller than wide.".into()),
        "wide-angle" => Some("Wide-angle: shot at 24 mm or less (full-frame equivalent).".into()),
        "telephoto" => Some("Telephoto: shot at 135 mm or more (full-frame equivalent).".into()),
        "low-light" => Some("Low-light: ISO 3200 or more.".into()),
        "long-exposure" => Some("Long exposure: a shutter of one second or longer.".into()),
        "action" => Some("Action: a shutter of 1/1000 s or faster.".into()),
        "daylight" => Some("Daylight: taken between 06:00 and 18:00 by the camera's clock.".into()),
        "night" => Some("Night: taken between 21:00 and 05:00 by the camera's clock.".into()),
        _ => None,
    };
    words.unwrap_or_else(|| match kind.id {
        "objects" => format!("{tag}: the object detector found one. Click to show the boxes."),
        _ => format!("{tag}: {}", kind.note),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #677: the Tags card's order is problems, people and faces, objects, look, camera facts; blown-highlights is a
    /// problem and muted a look; search tags are the same words as before.
    #[test]
    fn the_kinds_are_ordered_problems_people_objects_look_camera_and_the_develop_tags_split() {
        assert_eq!(KINDS.map(|k| k.id), ["problems", "people", "objects", "look", "camera"]);
        let stats = ImageStats { luma_mean: 40.0, luma_std: 30.0, clip_high: 0.1, chroma_mean: 0.05, r_mean: 150.0, b_mean: 100.0, ..Default::default() };
        let exif = ExifFacts { width: Some(4000), height: Some(6000), ..Default::default() };
        let t = FrameTags::of(Some(&exif), Some(&stats), None);
        assert!(t.problems.contains(&"blown-highlights".to_string()) && t.problems.contains(&"underexposed".to_string()), "{:?}", t.problems);
        assert!(t.look.contains(&"muted".to_string()) && t.look.contains(&"flat".to_string()) && t.look.contains(&"warm-cast".to_string()), "{:?}", t.look);
        assert!(!t.problems.iter().any(|p| t.look.contains(p)), "a tag is in one kind");
        let all = t.all();
        let at = |tag: &str| all.iter().position(|x| x == tag).unwrap();
        assert!(at("blown-highlights") < at("muted") && at("muted") < at("tall"), "{all:?}");
        for tag in &all {
            assert!(!tip_of(KINDS.iter().find(|k| t.of_kind(k).contains(tag)).unwrap(), tag).is_empty());
        }
        assert!(tip_of(&LOOK, "muted").contains("below 10%") && tip_of(&LOOK, "muted").contains("preview"));
        assert!(tip_of(&OBJECTS, "dog").contains("dog"), "a detector class gets words of its own");
    }

    /// #689: the red `dark-corners` problem tag: from the corner reading, in the problems group, with its tooltip.
    #[test]
    fn dark_corners_is_a_red_problem_tag_from_the_corner_reading() {
        let at = |c: f64| crate::tags_from_stats(&ImageStats { luma_mean: 90.0, luma_std: 50.0, chroma_mean: 0.2, r_mean: 100.0, b_mean: 100.0, corner_dark: c, ..Default::default() });
        assert!(at(0.80).contains(&"dark-corners".to_string()), "{:?}", at(0.80));
        assert!(!at(0.50).contains(&"dark-corners".to_string()) && !at(0.0).contains(&"dark-corners".to_string()));
        assert!(PROBLEM_TAGS.contains(&"dark-corners"));
        let tip = tip_of(&PROBLEMS, "dark-corners");
        assert!(tip.contains("Corners") && tip.contains("filter"), "{tip}");
    }

    #[test]
    fn each_kind_comes_from_its_own_source_and_all_keeps_the_order() {
        let exif = ExifFacts { width: Some(4000), height: Some(6000), iso: Some(6400), ..Default::default() };
        let stats = ImageStats { luma_mean: 40.0, luma_std: 30.0, r_mean: 150.0, b_mean: 100.0, ..Default::default() };
        let s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: vec![], tiled: false, persons_searched: true, objects: vec![] };
        let t = FrameTags::of(Some(&exif), Some(&stats), Some(&s));
        assert_eq!(t.camera, ["tall", "low-light"]);
        assert!(t.problems.contains(&"underexposed".to_string()) && t.look.contains(&"warm-cast".to_string()), "{:?} {:?}", t.problems, t.look);
        assert_eq!(t.people, ["no-people"]);
        assert_eq!(t.all().last().map(String::as_str), Some("low-light"), "camera facts come last");
        assert_eq!(t.all()[0], "underexposed", "problems come first");
        assert_eq!(FrameTags::of(None, None, None), FrameTags::default());
    }
}

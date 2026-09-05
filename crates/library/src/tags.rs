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
//! (`search_by_tag` and the frame listings in the app's MCP server) reaches it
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

pub const DEVELOP: TagKind = TagKind {
    id: "develop",
    title: "Develop state",
    note: "From the image-stats pass's measures of the camera's embedded preview, as stored in the catalog: underexposed or overexposed, blown-highlights (5% of the frame at pure white) and crushed-blacks, flat or high-contrast, low-key or high-key, muted or vivid, warm-cast or cool-cast. A dash until that pass has read the frame, or when none applies.",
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

/// Every kind, in the order the report lists them.
pub const KINDS: [&TagKind; 4] = [&CAMERA, &DEVELOP, &PEOPLE, &OBJECTS];

/// A frame's tags, by kind. Each list is in its source's stable order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameTags {
    pub camera: Vec<String>,
    pub develop: Vec<String>,
    pub people: Vec<String>,
    pub objects: Vec<String>,
}

impl FrameTags {
    /// The tags these inputs give. A missing input gives no tags of its kind.
    pub fn of(exif: Option<&ExifFacts>, stats: Option<&ImageStats>, subjects: Option<&Subjects>) -> FrameTags {
        FrameTags {
            camera: exif.map(storylight_ingest::capture::tags_from_exif).unwrap_or_default(),
            develop: stats.map(crate::tags_from_stats).unwrap_or_default(),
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
            "develop" => &self.develop,
            "objects" => &self.objects,
            _ => &self.people,
        }
    }

    /// Every tag, camera facts first, then develop state, people, then objects.
    pub fn all(&self) -> Vec<String> {
        KINDS.iter().flat_map(|k| self.of_kind(k).iter().cloned()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_comes_from_its_own_source_and_all_keeps_the_order() {
        let exif = ExifFacts { width: Some(4000), height: Some(6000), iso: Some(6400), ..Default::default() };
        let stats = ImageStats { luma_mean: 40.0, luma_std: 30.0, r_mean: 150.0, b_mean: 100.0, ..Default::default() };
        let s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: vec![], tiled: false, persons_searched: true, objects: vec![] };
        let t = FrameTags::of(Some(&exif), Some(&stats), Some(&s));
        assert_eq!(t.camera, ["tall", "low-light"]);
        assert!(t.develop.contains(&"underexposed".to_string()) && t.develop.contains(&"warm-cast".to_string()), "{:?}", t.develop);
        assert_eq!(t.people, ["no-people"]);
        assert_eq!(t.all()[..2], ["tall", "low-light"]);
        assert_eq!(t.all().last().map(String::as_str), Some("no-people"));
        assert_eq!(FrameTags::of(None, None, None), FrameTags::default());
    }
}

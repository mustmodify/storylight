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
//! The user's hand corrections (#691) are stored, as a short list of adds and removes per photo, and applied on top of
//! the derived tags by [`FrameTags::corrected`]; they survive any re-measuring because the measuring never touches them.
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

/// The version of the rules that turn stored numbers into tags (#530): every threshold and word list behind [`FrameTags`]. The catalog's tags
/// lines are stored with the version that wrote them; raise this number in the same change that alters any rule (a threshold, a new tag,
/// a renamed one) and the app rewrites every line in the background from the stored records, with no decode and no re-measure.
pub const TAG_RULES: u32 = 3; // 2: the scene tags from the stored words (#120); 3: flat and high-contrast read the brightness spread (#193)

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
    note: "From the same measures of the camera's embedded preview (not of the edit): flat or high-contrast, low-key or high-key, muted or vivid, warm-cast or cool-cast; and, from the region model's stored share of the picture in each scene family, sky (a fifth of the frame or more), flower (a tenth or more) and beach (a tenth or more sand). Often on purpose, so never a problem by itself.",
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
    /// The tags in the lists above that the user added by hand (#691), including one the analysis also found.
    pub added: Vec<String>,
    /// The tags the analysis found and the user removed: gone from the lists above, kept here so the card can show them
    /// struck through and offer to restore them.
    pub removed: Vec<String>,
}

/// The user's hand corrections of one photo's tags (#691): the tags added, and the tags removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagCorrections {
    pub add: Vec<String>,
    pub remove: Vec<String>,
}

impl TagCorrections {
    pub fn is_empty(&self) -> bool {
        self.add.is_empty() && self.remove.is_empty()
    }
}

/// The longest tag kept, in characters.
pub const MAX_TAG_CHARS: usize = 40;

/// A word as a tag: lower case, its words joined by hyphens ("Sports Ball" is `sports-ball`). An empty or over-long one
/// is an error, never a silent no-op.
pub fn normalise_tag(word: &str) -> Result<String, String> {
    let tag = word.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-");
    if tag.is_empty() {
        return Err(format!("\"{word}\" is not a tag: use letters or digits"));
    }
    if tag.chars().count() > MAX_TAG_CHARS {
        return Err(format!("the tag is {} characters; at most {MAX_TAG_CHARS}", tag.chars().count()));
    }
    Ok(tag)
}

/// The kinds' own words, for putting a hand-added tag where its kind already owns the word.
const PEOPLE_WORDS: [&str; 6] = ["person", "people", "face", "no-people", "smiling", "eyes-closed"];
const LOOK_WORDS: [&str; 19] =
    ["flat", "high-contrast", "low-key", "high-key", "muted", "vivid", "warm-cast", "cool-cast", "sky", "flower", "beach", "waterfall", "river", "sunset", "clouds", "outdoor", "indoor", "backlit", "studio"];
const CAMERA_WORDS: [&str; 9] = ["wide", "tall", "wide-angle", "telephoto", "low-light", "long-exposure", "action", "daylight", "night"];

/// The kind that owns `tag`: a word a kind knows, else Objects (what a hand-added word mostly is).
pub fn kind_of(tag: &str) -> &'static TagKind {
    if PROBLEM_TAGS.contains(&tag) {
        &PROBLEMS
    } else if PEOPLE_WORDS.contains(&tag) {
        &PEOPLE
    } else if LOOK_WORDS.contains(&tag) {
        &LOOK
    } else if CAMERA_WORDS.contains(&tag) {
        &CAMERA
    } else {
        &OBJECTS
    }
}

/// Every word the Tags card can suggest for a hand-added tag: each kind's vocabulary and the detector's classes.
pub fn vocabulary() -> Vec<String> {
    let mut v: Vec<String> = PROBLEM_TAGS.iter().chain(&PEOPLE_WORDS).chain(&LOOK_WORDS).chain(&CAMERA_WORDS).map(|s| s.to_string()).collect();
    v.push("animal".into());
    v.extend(storylight_vision::rtdetr::OBJECT_CLASSES.iter().map(|c| c.1.to_string()));
    v.sort();
    v.dedup();
    v
}

fn is_animal_class(tag: &str) -> bool {
    storylight_vision::rtdetr::OBJECT_CLASSES.iter().any(|c| c.1 == tag && c.2)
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
            ..Default::default()
        }
    }

    /// These tags with the scene tags (sky, flower, beach) of the stored scene shares added to the look (#789).
    pub fn with_scene(mut self, scene: Option<&crate::scene::SceneShares>) -> FrameTags {
        if let Some(s) = scene {
            for t in crate::scene::tags_of(s) {
                if !self.look.contains(&t) {
                    self.look.push(t);
                }
            }
        }
        self
    }

    /// These tags with the describe-the-photo words (waterfall, river, sunset, clouds) of the stored embedding added to the look (#790).
    pub fn with_described(mut self, e: Option<&crate::describe::Embedding>) -> FrameTags {
        if let Some(e) = e {
            for t in crate::describe_words::described_tags(e) {
                if !self.look.contains(&t) {
                    self.look.push(t);
                }
            }
        }
        self
    }

    /// The tags of the frame at `path` from what is stored about it: the
    /// catalog's EXIF and stats blobs (as JSON, as the catalog holds them), the
    /// frame's analysis record, and the user's hand corrections of this photo's
    /// tags. Reads, never decodes. What search uses.
    pub fn stored(path: &str, exif_json: Option<&str>, stats_json: Option<&str>, corrections: &TagCorrections) -> FrameTags {
        let exif = exif_json.and_then(|j| serde_json::from_str::<ExifFacts>(j).ok());
        let stats = stats_json.and_then(|j| serde_json::from_str::<ImageStats>(j).ok());
        let m = crate::analysis::stored(Path::new(path));
        let (subjects, scene, clip) = match m {
            Some(m) => (m.subjects, m.scene, m.clip),
            None => (None, None, None),
        };
        FrameTags::of(exif.as_ref(), stats.as_ref(), subjects.as_ref()).with_scene(scene.as_ref()).with_described(clip.as_ref()).corrected(corrections)
    }

    fn list_mut(&mut self, kind: &TagKind) -> &mut Vec<String> {
        match kind.id {
            "camera" => &mut self.camera,
            "problems" => &mut self.problems,
            "look" => &mut self.look,
            "objects" => &mut self.objects,
            _ => &mut self.people,
        }
    }

    /// These tags with the user's corrections on top (#691): each removal drops the tag (and is kept in `removed` when the
    /// analysis had it), each addition puts a tag the analysis did not give in the kind that owns its word (and marks
    /// it `added`, also when the analysis found it too). An animal class brings `animal`, as the detector does, and the
    /// last animal class leaving takes a derived `animal` with it.
    pub fn corrected(mut self, c: &TagCorrections) -> FrameTags {
        for tag in &c.remove {
            let mut found = false;
            for kind in KINDS {
                let list = self.list_mut(kind);
                if let Some(i) = list.iter().position(|t| t == tag) {
                    list.remove(i);
                    found = true;
                }
            }
            if found && !self.removed.contains(tag) {
                self.removed.push(tag.clone());
            }
        }
        for tag in &c.add {
            if c.remove.contains(tag) {
                continue;
            }
            let list = self.list_mut(kind_of(tag));
            if !list.contains(tag) {
                list.push(tag.clone());
            }
            self.added.push(tag.clone());
        }
        let has_class = self.objects.iter().any(|t| is_animal_class(t));
        let hand_animal = c.add.iter().any(|t| t == "animal");
        if has_class && !self.objects.iter().any(|t| t == "animal") && !c.remove.iter().any(|t| t == "animal") {
            let at = self.objects.iter().position(|t| is_animal_class(t)).unwrap_or(0);
            self.objects.insert(at, "animal".into());
        } else if !has_class && !hand_animal {
            self.objects.retain(|t| t != "animal");
        }
        self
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
        "flat" => Some(format!("Flat: little contrast (brightness spread below {}), {preview}.", crate::FLAT_SPREAD)),
        "high-contrast" => Some(format!("High contrast: brightness spread above {}, {preview}.", crate::HIGH_CONTRAST_SPREAD)),
        "low-key" => Some(format!("Low-key: more than 60% of the frame is dark, {preview}.")),
        "high-key" => Some(format!("High-key: more than 60% of the frame is bright, {preview}.")),
        "muted" => Some(format!("Muted: mean saturation below 10%, {preview}.")),
        "vivid" => Some(format!("Vivid: mean saturation above 35%, {preview}.")),
        "warm-cast" => Some(format!("Warm cast: red runs more than 25 above blue on average, {preview}.")),
        "cool-cast" => Some(format!("Cool cast: blue runs more than 25 above red on average, {preview}.")),
        "sky" => Some("Sky: the region model puts a fifth or more of the picture in sky, measured on the camera's embedded preview.".into()),
        "flower" => Some("Flower: the region model puts a tenth or more of the picture in flowers, measured on the camera's embedded preview.".into()),
        "beach" => Some("Beach: the region model puts a tenth or more of the picture in sand, measured on the camera's embedded preview.".into()),
        "waterfall" => Some("Waterfall: the image-text model finds the picture closer to \"waterfall\" than to a plain \"a photo\" (a margin of 2 or more), measured on the camera's embedded preview. A cascade often has river too.".into()),
        "river" => Some("River: the image-text model finds the picture closer to \"river\" than to a plain \"a photo\" (a margin of 2 or more), measured on the camera's embedded preview.".into()),
        "sunset" => Some("Sunset: the image-text model finds the picture closer to \"sunset\" than to a plain \"a photo\" (a margin of 1.5 or more), measured on the camera's embedded preview; a sunrise counts too.".into()),
        "clouds" => Some("Clouds: the image-text model finds the picture closer to \"clouds\" than to a plain \"a photo\" (a margin of 1.5 or more), measured on the camera's embedded preview.".into()),
        "outdoor" => Some("Outdoor: the image-text model finds the picture closer to \"outdoor\" than to a plain \"a photo\" (a margin of 1.3 or more), measured on the camera's embedded preview. Checked by eye on 160 frames: all were outdoors.".into()),
        "indoor" => Some("Indoor: the image-text model finds the picture closer to \"indoor\" than to a plain \"a photo\" (a margin of 1.3 or more), measured on the camera's embedded preview. Strict: it misses many indoor pictures rather than call an outdoor one indoor.".into()),
        "backlit" => Some("Backlit: the image-text model finds the picture closer to \"backlit\" than to a plain \"a photo\" (a margin of 1.8 or more), measured on the camera's embedded preview: the light is behind the subject, often with rays.".into()),
        "studio" => Some("Studio: the image-text model finds the picture closer to \"studio\" than to a plain \"a photo\" (a margin of 2 or more), measured on the camera's embedded preview: a backdrop and set lighting.".into()),
        "person" => Some("Person: the person detector found at least one (or a face with no person box). Click to show the boxes.".into()),
        "people" => Some("People: the person detector found two or more. Click to show the boxes.".into()),
        "face" => Some("Face: the face detector found at least one. Click to show the boxes and landmarks.".into()),
        "no-people" => Some("No people: the detectors ran and found nobody.".into()),
        "smiling" => Some("Smiling: a face's smile coefficients (MediaPipe Blendshapes) average 0.45 or more.".into()),
        "eyes-closed" => Some("Eyes closed: both of a face's blink coefficients are 0.7 or more.".into()),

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

/// The confidence behind a detector tag, for the tag's chip (#517): the best score among the boxes that gave it, and how many boxes
/// there are. `animal` is every animal box, a class is its own boxes, `person` / `people` the person boxes, `face` the faces; `smiling`
/// and `eyes-closed` are the faces that have the word, scored by the number the rule reads (the mean smile coefficient, the lower
/// blink coefficient). None for a tag the detectors do not score (a region tag, a look word, a camera fact) or one with no box.
pub fn tag_confidence(s: &Subjects, tag: &str) -> Option<(f32, usize)> {
    fn best(scores: impl Iterator<Item = f32>) -> Option<(f32, usize)> {
        scores.fold(None, |acc, v| match acc {
            None => Some((v, 1)),
            Some((b, n)) => Some((b.max(v), n + 1)),
        })
    }
    match tag {
        "animal" => best(s.objects.iter().filter(|o| o.animal).map(|o| o.score)),
        "person" | "people" => best(s.persons.iter().map(|p| p.score)),
        "face" => best(s.faces.iter().map(|f| f.score)),
        "smiling" | "eyes-closed" => {
            let word = tag.replace('-', " ");
            best(s.faces.iter().filter_map(|f| f.eyes.as_ref()).filter(|e| crate::expression::shipped_words(e).contains(&word.as_str())).map(|e| {
                match (tag, e.expression.as_ref()) {
                    ("smiling", Some(x)) => (x.smile[0] + x.smile[1]) / 2.0,
                    _ => e.blink[0].min(e.blink[1]),
                }
            }))
        }
        other => best(s.objects.iter().filter(|o| o.class == other).map(|o| o.score)),
    }
}

/// A score as the chip shows it: a whole percent, and the count of boxes when there are several ("92%", "92% x3" with the times sign).
pub fn confidence_words(score: f32, count: usize) -> String {
    let pct = format!("{:.0}%", (score * 100.0).clamp(0.0, 100.0));
    if count > 1 { format!("{pct} \u{d7}{count}") } else { pct }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(class: &str, animal: bool, score: f32) -> crate::subjects::Object {
        crate::subjects::Object { class: class.into(), animal, rect: crate::subjects::Rect { x1: 0.1, y1: 0.1, x2: 0.4, y2: 0.4 }, score }
    }

    /// #517: the number behind a detector tag is the best score of its boxes and the box count; a whole percent in words.
    #[test]
    fn the_confidence_behind_a_tag_is_the_best_box_with_the_count() {
        let mut s = crate::subjects::Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: vec![], tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 };
        s.objects = vec![obj("bird", true, 0.8), obj("bird", true, 0.92), obj("zebra", true, 0.9), obj("tie", false, 0.8)];
        assert_eq!(tag_confidence(&s, "bird"), Some((0.92, 2)));
        assert_eq!(tag_confidence(&s, "animal"), Some((0.92, 3)), "every animal box");
        assert_eq!(tag_confidence(&s, "tie"), Some((0.8, 1)));
        assert_eq!(tag_confidence(&s, "sky"), None, "a region tag is not a detector's");
        assert_eq!(confidence_words(0.92, 3), "92% \u{d7}3");
        assert_eq!(confidence_words(0.755, 1), "76%");
        assert_eq!(confidence_words(1.2, 1), "100%", "never over 100");
    }

    fn tags(problems: &[&str], objects: &[&str]) -> FrameTags {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        FrameTags { problems: v(problems), objects: v(objects), ..Default::default() }
    }

    fn fix(add: &[&str], remove: &[&str]) -> TagCorrections {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        TagCorrections { add: v(add), remove: v(remove) }
    }

    /// #691: a removed tag is gone from its list and kept in `removed`; the correction is applied to whatever the
    /// analysis gives, so a re-measure that finds the tag again does not bring it back.
    #[test]
    fn a_removed_tag_stays_gone_however_often_it_is_derived_again() {
        let c = fix(&[], &["dark-corners"]);
        for _ in 0..2 {
            let t = tags(&["dark-corners", "underexposed"], &[]).corrected(&c);
            assert_eq!(t.problems, ["underexposed"]);
            assert_eq!(t.removed, ["dark-corners"]);
            assert!(!t.all().contains(&"dark-corners".to_string()));
        }
        let t = tags(&["underexposed"], &[]).corrected(&c);
        assert!(t.removed.is_empty(), "a tag the analysis no longer gives is nothing to show struck through: {t:?}");
    }

    /// #691: an added tag goes to the kind that owns its word, else Objects, and is marked as the user's.
    #[test]
    fn an_added_tag_goes_to_the_kind_that_owns_its_word_and_is_marked_yours() {
        let t = tags(&[], &[]).corrected(&fix(&["dark-corners", "person", "vivid", "night", "spoon"], &[]));
        assert_eq!(t.problems, ["dark-corners"]);
        assert_eq!(t.people, ["person"]);
        assert_eq!(t.look, ["vivid"]);
        assert_eq!(t.camera, ["night"]);
        assert_eq!(t.objects, ["spoon"], "a word no kind knows is an object");
        assert_eq!(t.added.len(), 5);
        let both = tags(&[], &["spoon"]).corrected(&fix(&["spoon"], &[]));
        assert_eq!((both.objects, both.added), (vec!["spoon".to_string()], vec!["spoon".to_string()]), "found too: once in the line, still yours");
    }

    /// #691: an animal class brings `animal`, as the detector does; the last animal class leaving takes a derived
    /// `animal` with it, but a hand-added `animal` stays.
    #[test]
    fn an_animal_class_brings_animal_and_the_last_one_leaving_takes_it() {
        let t = tags(&[], &[]).corrected(&fix(&["bird"], &[]));
        assert_eq!(t.objects, ["animal", "bird"]);
        assert_eq!(t.added, ["bird"], "animal is derived, not the user's");
        let t = tags(&[], &["animal", "bird"]).corrected(&fix(&[], &["bird"]));
        assert!(t.objects.is_empty() && t.removed == ["bird"], "{t:?}");
        let t = tags(&[], &["animal", "bird", "bear"]).corrected(&fix(&[], &["bird"]));
        assert_eq!(t.objects, ["animal", "bear"], "another animal is left");
        let t = tags(&[], &["animal", "bird"]).corrected(&fix(&["animal"], &["bird"]));
        assert_eq!(t.objects, ["animal"], "animal added by hand stays");
        let t = tags(&[], &["animal", "bird"]).corrected(&fix(&[], &["animal"]));
        assert_eq!(t.objects, ["bird"], "and animal can be removed by hand while its class stays");
    }

    /// #691: "Sports Ball" is `sports-ball`; an empty or over-long tag is an error, not a silent no-op.
    #[test]
    fn a_hand_typed_tag_is_normalised_and_an_empty_one_is_an_error() {
        assert_eq!(normalise_tag("Sports Ball").unwrap(), "sports-ball");
        assert_eq!(normalise_tag("  wine_glass ").unwrap(), "wine-glass");
        assert!(normalise_tag("   ").is_err() && normalise_tag("--").is_err());
        assert!(normalise_tag(&"a".repeat(MAX_TAG_CHARS + 1)).is_err());
        assert!(normalise_tag(&"a".repeat(MAX_TAG_CHARS)).is_ok());
        assert!(vocabulary().contains(&"bird".to_string()) && vocabulary().contains(&"dark-corners".to_string()));
    }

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

    /// #193: `flat` and `high-contrast` read the same 5-to-95 brightness spread the contrast grade reads, not the deviation, so a frame cannot be tagged flat and
    /// grade as a well-contrasted one.
    #[test]
    fn the_flat_and_high_contrast_tags_read_the_spread_the_contrast_grade_reads() {
        let at = |spread: f64, std: f64| crate::tags_from_stats(&ImageStats { luma_mean: 100.0, luma_std: std, luma_spread: spread, chroma_mean: 0.2, r_mean: 100.0, b_mean: 100.0, ..Default::default() });
        let has = |t: &[String], x: &str| t.iter().any(|s| s == x);
        assert!(has(&at(110.0, 60.0), "flat"), "a narrow spread is flat whatever the deviation says");
        assert!(!has(&at(130.0, 30.0), "flat"), "a deviation of 30 no longer makes a wide spread flat");
        assert!(!has(&at(crate::FLAT_SPREAD, 60.0), "flat") && !has(&at(crate::HIGH_CONTRAST_SPREAD, 60.0), "high-contrast"), "the cuts themselves are neither");
        assert!(has(&at(240.0, 50.0), "high-contrast"));
        assert!(!has(&at(200.0, 90.0), "high-contrast"), "a high deviation alone no longer makes it high-contrast");
        assert!(crate::FLAT_SPREAD < 160.0, "a frame tagged flat is below the contrast grade's top (160 and more)");
    }

    #[test]
    fn each_kind_comes_from_its_own_source_and_all_keeps_the_order() {
        let exif = ExifFacts { width: Some(4000), height: Some(6000), iso: Some(6400), ..Default::default() };
        let stats = ImageStats { luma_mean: 40.0, luma_std: 30.0, r_mean: 150.0, b_mean: 100.0, ..Default::default() };
        let s = Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (10, 10), persons: vec![], faces: vec![], tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 };
        let t = FrameTags::of(Some(&exif), Some(&stats), Some(&s));
        assert_eq!(t.camera, ["tall", "low-light"]);
        assert!(t.problems.contains(&"underexposed".to_string()) && t.look.contains(&"warm-cast".to_string()), "{:?} {:?}", t.problems, t.look);
        assert_eq!(t.people, ["no-people"]);
        assert_eq!(t.all().last().map(String::as_str), Some("low-light"), "camera facts come last");
        assert_eq!(t.all()[0], "underexposed", "problems come first");
        assert_eq!(FrameTags::of(None, None, None), FrameTags::default());
    }

    /// #789: the scene tags (sky, flower, beach) are derived from the stored shares into the look, by hand-added words too.
    #[test]
    fn the_scene_tags_are_read_from_the_stored_shares_into_the_look() {
        let mut classes = vec![0.0f32; 150];
        classes[2] = 0.3; // sky
        classes[46] = 0.15; // sand
        let shares = crate::scene::SceneShares::of_classes(&classes);
        let t = FrameTags::default().with_scene(Some(&shares));
        assert_eq!(t.look, ["sky", "beach"]);
        assert_eq!(t.all(), ["sky", "beach"]);
        assert_eq!(FrameTags::default().with_scene(None), FrameTags::default(), "no stored shares, no scene tags");
        // twice is the same as once
        assert_eq!(t.clone().with_scene(Some(&shares)).look, ["sky", "beach"]);
        // a hand removal survives a re-measure, and the words are the look's own
        let c = TagCorrections { add: vec![], remove: vec!["sky".into()] };
        let t = t.corrected(&c);
        assert_eq!(t.look, ["beach"]);
        assert_eq!(t.removed, ["sky"]);
        assert!(["sky", "flower", "beach"].iter().all(|w| kind_of(w).id == "look" && vocabulary().contains(&w.to_string())));
        assert!(tip_of(&LOOK, "flower").contains("a tenth"));
    }
}

/// The rules behind every tag are pinned (#530): the tags lines in the catalog follow [`TAG_RULES`], so a rule changed without a new version
/// would leave stale lines that nothing rewrites. This hashes the source of each rule (every cut and word list; comments and spacing do not
/// count) and compares it with the hash pinned below, to be updated in the same change that bumps `TAG_RULES`.
#[cfg(test)]
mod rules_pin {
    /// A region of `src` from the first `start` to the next `end` (or the end of the file when `end` is empty), with whole-line comments and
    /// all whitespace taken out.
    fn region(name: &str, src: &str, start: &str, end: &str) -> String {
        let src = &src.replace("\r\n", "\n");
        let at = src.find(start).unwrap_or_else(|| panic!("{name}: no `{start}`; update the tag-rules pin to follow the move"));
        let rest = &src[at..];
        let stop = if end.is_empty() { rest.len() } else { rest.find(end).unwrap_or_else(|| panic!("{name}: no `{end}`; update the tag-rules pin to follow the move")) };
        rest[..stop].lines().filter(|l| !l.trim_start().starts_with("//")).flat_map(|l| l.split_whitespace()).collect::<Vec<_>>().concat()
    }

    fn fnv(text: &str) -> u64 {
        text.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
    }

    /// Update this together with `TAG_RULES` when the test below fails.
    const PINNED: (u32, u64) = (3, 17878360508214304217);

    #[test]
    fn a_changed_tag_rule_comes_with_a_new_tag_rules_version() {
        let rules = [
            region("camera facts", include_str!("../../ingest/src/capture.rs"), "pub fn tags_from_exif", "#[cfg(test)]"),
            region("develop state", include_str!("lib.rs"), "pub fn tags_from_stats", "/// The 512 x 512 copy"),
            region("people and objects", include_str!("subjects.rs"), "pub fn tags_of(s: &Subjects)", "#[cfg(test)]\nmod pool_tests"),
            region("scene shares", include_str!("scene.rs"), "pub const FAMILIES", "#[cfg(test)]"),
            region("described words", include_str!("describe.rs"), "pub const CUTS", "/// Whether the image model's file"),
            region("face words", include_str!("expression.rs"), "pub const SMILE", "/// How many degrees of gaze"),
        ];
        let hash = fnv(&rules.concat());
        assert!(
            PINNED == (super::TAG_RULES, hash),
            "tag rules changed: bump TAG_RULES and update the pinned hash. Now TAG_RULES = {}, hash = {hash}; pinned {:?}",
            super::TAG_RULES,
            PINNED
        );
    }
}

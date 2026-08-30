//! The ADE20K-150 label set (the order every ADE20K semantic model here
//! outputs, index 0 = wall), and the groups the masking trial selects by.

/// ADE20K's 150 class names, in model output order.
pub const CLASSES: [&str; 150] = [
    "wall", "building", "sky", "floor", "tree", "ceiling", "road", "bed", "windowpane", "grass",
    "cabinet", "sidewalk", "person", "earth", "door", "table", "mountain", "plant", "curtain", "chair",
    "car", "water", "painting", "sofa", "shelf", "house", "sea", "mirror", "rug", "field",
    "armchair", "seat", "fence", "desk", "rock", "wardrobe", "lamp", "bathtub", "railing", "cushion",
    "base", "box", "column", "signboard", "chest of drawers", "counter", "sand", "sink", "skyscraper", "fireplace",
    "refrigerator", "grandstand", "path", "stairs", "runway", "case", "pool table", "pillow", "screen door", "stairway",
    "river", "bridge", "bookcase", "blind", "coffee table", "toilet", "flower", "book", "hill", "bench",
    "countertop", "stove", "palm", "kitchen island", "computer", "swivel chair", "boat", "bar", "arcade machine", "hovel",
    "bus", "towel", "light", "truck", "tower", "chandelier", "awning", "streetlight", "booth", "television receiver",
    "airplane", "dirt track", "apparel", "pole", "land", "bannister", "escalator", "ottoman", "bottle", "buffet",
    "poster", "stage", "van", "ship", "fountain", "conveyer belt", "canopy", "washer", "plaything", "swimming pool",
    "stool", "barrel", "basket", "waterfall", "tent", "bag", "minibike", "cradle", "oven", "ball",
    "food", "step", "tank", "trade name", "microwave", "pot", "animal", "bicycle", "lake", "dishwasher",
    "screen", "blanket", "sculpture", "hood", "sconce", "vase", "traffic light", "tray", "ashcan", "fan",
    "pier", "crt screen", "plate", "monitor", "bulletin board", "shower", "radiator", "glass", "clock", "flag",
];

/// A selectable region: a name, the ADE20K classes it unions, and the
/// overlay colour the trial draws it in.
#[derive(Debug, Clone, Copy)]
pub struct Group {
    pub name: &'static str,
    pub classes: &'static [usize],
    pub colour: [u8; 3],
}

/// The trial's groups. ADE20K has no snow or skin class: snow lands in
/// whatever the model thinks it resembles (earth, field, ...), and skin is
/// part of `person`.
pub const GROUPS: [Group; 6] = [
    Group { name: "sky", classes: &[2], colour: [40, 120, 255] },
    // tree, grass, plant, field, flower, palm
    Group { name: "foliage", classes: &[4, 9, 17, 29, 66, 72], colour: [40, 220, 40] },
    Group { name: "person", classes: &[12], colour: [255, 40, 200] },
    // water, sea, river, fountain, swimming pool, waterfall, lake
    Group { name: "water", classes: &[21, 26, 60, 104, 109, 113, 128], colour: [0, 230, 230] },
    // wall, building, house, skyscraper, hovel, tower, column, bridge
    Group { name: "building", classes: &[0, 1, 25, 48, 79, 84, 42, 61], colour: [255, 150, 0] },
    // earth, mountain, rock, sand, hill, land, path, road, dirt track
    Group { name: "ground", classes: &[13, 16, 34, 46, 68, 94, 52, 6, 91], colour: [150, 90, 40] },
];

/// The group index of each of the 150 classes, `None` for classes in no group.
pub fn group_of_class() -> [Option<usize>; 150] {
    let mut out = [None; 150];
    for (g, group) in GROUPS.iter().enumerate() {
        for &c in group.classes {
            out[c] = Some(g);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_name_the_classes_they_say_and_never_share_one() {
        assert_eq!(CLASSES[2], "sky");
        assert_eq!(CLASSES[4], "tree");
        assert_eq!(CLASSES[12], "person");
        assert_eq!(CLASSES[21], "water");
        assert_eq!(CLASSES[113], "waterfall");
        assert_eq!(CLASSES[128], "lake");
        let mut seen = [false; 150];
        for g in &GROUPS {
            for &c in g.classes {
                assert!(!seen[c], "class {} ({}) is in two groups", c, CLASSES[c]);
                seen[c] = true;
            }
        }
        let map = group_of_class();
        assert_eq!(map[2], Some(0));
        assert_eq!(map[66], Some(1), "flower is foliage");
        assert_eq!(map[3], None, "floor is in no group");
    }
}

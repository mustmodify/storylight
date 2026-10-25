//! Scene tags from the region model (#789): sky, flower and beach.
//!
//! The ADE20K region model that already makes the sky/plants/water masks labels every pixel of the picture with one of
//! 150 classes. What is STORED per photo is the share of the picture in each of a few scene FAMILIES (a family adds up
//! some classes: water is sea, river, lake and water); the tags are DERIVED on read from those shares, so a cut can move
//! without measuring a photo again. Mountain, water, waterfall and trees are stored but make no tag: by eye, one cut did
//! not split them (docs/design/scene-tags.md); they wait for the image-text model (#790).

use serde::{Deserialize, Serialize};

/// A scene family: its name and the ADE20K classes it adds up.
pub const FAMILIES: [(&str, &[usize]); 10] = [
    ("sky", &[2]),
    ("mountain", &[16, 68]),
    ("water", &[21, 26, 60, 128]),
    ("waterfall", &[113]),
    ("flower", &[66]),
    ("sand", &[46]),
    ("trees", &[4, 72]),
    ("grass", &[9]),
    ("field", &[29]),
    ("rock", &[34]),
];

/// What the shares were measured with: bump it when the family table changes, and every photo is measured again.
pub const MODELS: &str = "ade20k-b1+families1";

/// The cuts the tags are read at, from the eye check on 243 frames of 16 shoots (16 of 20 right or better each).
pub const SKY_MIN: f32 = 0.20;
pub const FLOWER_MIN: f32 = 0.10;
pub const SAND_MIN: f32 = 0.10;

/// One photo's share of each scene family, 0..1, in [`FAMILIES`] order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneShares {
    pub models: String,
    pub shares: Vec<f32>,
}

impl SceneShares {
    /// The family shares of the 150 per-class shares of the region model.
    pub fn of_classes(class_shares: &[f32]) -> SceneShares {
        let shares = FAMILIES.iter().map(|(_, cs)| cs.iter().map(|&c| class_shares.get(c).copied().unwrap_or(0.0)).sum::<f32>()).collect();
        SceneShares { models: MODELS.to_string(), shares }
    }

    /// The share of the family called `name` (0 when there is none such).
    pub fn share(&self, name: &str) -> f32 {
        FAMILIES.iter().position(|(n, _)| *n == name).and_then(|i| self.shares.get(i)).copied().unwrap_or(0.0)
    }

    /// Whether these shares were measured with the current family table.
    pub fn is_current(&self) -> bool {
        self.models == MODELS && self.shares.len() == FAMILIES.len()
    }
}

/// The scene tags of a photo, in a stable order: sky, flower, beach.
pub fn tags_of(s: &SceneShares) -> Vec<String> {
    if !s.is_current() {
        return Vec::new();
    }
    let mut v = Vec::new();
    if s.share("sky") >= SKY_MIN {
        v.push("sky".to_string());
    }
    if s.share("flower") >= FLOWER_MIN {
        v.push("flower".to_string());
    }
    if s.share("sand") >= SAND_MIN {
        v.push("beach".to_string());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(pairs: &[(usize, f32)]) -> Vec<f32> {
        let mut c = vec![0.0; 150];
        for &(i, v) in pairs {
            c[i] = v;
        }
        c
    }

    #[test]
    fn a_family_adds_up_its_classes() {
        let s = SceneShares::of_classes(&classes(&[(21, 0.1), (26, 0.05), (2, 0.3), (46, 0.12)]));
        assert!((s.share("water") - 0.15).abs() < 1e-6);
        assert!((s.share("sky") - 0.3).abs() < 1e-6);
        assert!((s.share("sand") - 0.12).abs() < 1e-6);
        assert_eq!(s.share("flower"), 0.0);
        assert_eq!(s.share("no-such-family"), 0.0);
    }

    #[test]
    fn the_tags_are_read_at_their_cuts_and_in_a_stable_order() {
        let at = |sky: f32, flower: f32, sand: f32| tags_of(&SceneShares::of_classes(&classes(&[(2, sky), (66, flower), (46, sand)])));
        assert_eq!(at(0.20, 0.10, 0.10), ["sky", "flower", "beach"], "each cut counts from its own value");
        assert!(at(0.19, 0.09, 0.09).is_empty());
        assert_eq!(at(0.5, 0.0, 0.0), ["sky"]);
        assert_eq!(at(0.0, 0.0, 0.3), ["beach"]);
    }

    #[test]
    fn mountain_water_and_trees_make_no_tag() {
        let s = SceneShares::of_classes(&classes(&[(16, 0.6), (21, 0.6), (4, 0.9)]));
        assert!(tags_of(&s).is_empty(), "stored, but one cut did not split them by eye");
        assert!(s.share("mountain") > 0.5 && s.share("water") > 0.5 && s.share("trees") > 0.5);
    }

    #[test]
    fn shares_from_another_family_table_make_no_tags() {
        let mut s = SceneShares::of_classes(&classes(&[(2, 0.9)]));
        s.models = "older".into();
        assert!(!s.is_current() && tags_of(&s).is_empty());
        let short = SceneShares { models: MODELS.into(), shares: vec![0.9] };
        assert!(tags_of(&short).is_empty());
    }
}

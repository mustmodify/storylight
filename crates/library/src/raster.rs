//! The one format for anything drawn over a photo: a single channel of 8-bit
//! values covering the whole frame (docs/design/focus-map.md §6a).
//!
//! A *map* is a measurement (a [`crate::sharpness_map::SharpnessMap`]): it can
//! be shown but not edited through. A *mask* is an edit selection (gradient,
//! colour range, subject): it can be shown and applied. Both hand over a
//! `Raster` to be drawn, so one overlay path serves both: uploaded as an
//! `R8Unorm` texture in Develop's shader, or as a CSS `mask-image` in the page.
//!
//! A raster is in the frame's **stored orientation**, the space Develop's
//! working image is in, so Develop's orientation, straighten and crop apply to
//! it unchanged; anything showing an upright thumbnail rotates it the same way.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    /// Row-major, one byte per cell: 0 nothing, 255 full strength.
    pub data: Vec<u8>,
}

impl Raster {
    pub fn new(width: u32, height: u32) -> Raster {
        Raster { width, height, data: vec![0; (width * height) as usize] }
    }

    pub fn get(&self, x: u32, y: u32) -> u8 {
        self.data[(y * self.width + x) as usize]
    }
}

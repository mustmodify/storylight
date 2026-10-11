//! Every picture the HDR screen shows is upright (#723 step 1). The merge works in sensor orientation (the raw's own
//! pixel order); the photo view and the sources go through `thumbSrc`, which applies the Base's EXIF orientation, so
//! the Problems picture, the Draft, a region's crop and the map the screen reads clicks and marquee drags from are
//! turned the same way before they leave the backend. The screen's clicks are fractions of the picture, so a map and
//! a picture turned alike keep a click on the region it hits.

use std::path::Path;

/// The size of a picture once EXIF orientation `o` is applied: 5 to 8 turn it a quarter.
pub fn oriented_dims(o: u32, w: usize, h: usize) -> (usize, usize) {
    if matches!(o, 5..=8) {
        (h, w)
    } else {
        (w, h)
    }
}

/// Where the point (x, y) of a `w` x `h` picture lands once orientation `o` is applied.
pub fn oriented_point(o: u32, w: usize, h: usize, x: usize, y: usize) -> (usize, usize) {
    match o {
        2 => (w - 1 - x, y),
        3 => (w - 1 - x, h - 1 - y),
        4 => (x, h - 1 - y),
        5 => (y, x),
        6 => (h - 1 - y, x),
        7 => (h - 1 - y, w - 1 - x),
        8 => (y, w - 1 - x),
        _ => (x, y),
    }
}

/// A `w` x `h` grid of cells (row by row) with orientation `o` applied: the new grid and its width and height.
pub fn orient_grid<T: Copy>(src: &[T], w: usize, h: usize, o: u32) -> (Vec<T>, usize, usize) {
    if !(2..=8).contains(&o) || src.len() < w * h {
        return (src.to_vec(), w, h);
    }
    let (dw, dh) = oriented_dims(o, w, h);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..dh {
        for x in 0..dw {
            // the source cell that lands on (x, y): the inverse of `oriented_point`
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            out.push(src[sy * w + sx]);
        }
    }
    (out, dw, dh)
}

/// RGB bytes (`w` x `h`) with orientation `o` applied.
pub fn orient_rgb(rgb: Vec<u8>, w: usize, h: usize, o: u32) -> (Vec<u8>, usize, usize) {
    if !(2..=8).contains(&o) || rgb.len() < w * h * 3 {
        return (rgb, w, h);
    }
    let px: Vec<[u8; 3]> = rgb.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    let (out, dw, dh) = orient_grid(&px, w, h, o);
    (out.into_iter().flatten().collect(), dw, dh)
}

/// A picture with orientation `o` applied.
pub fn orient_image(img: image::RgbImage, o: u32) -> image::RgbImage {
    if !(2..=8).contains(&o) {
        return img;
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    let (raw, dw, dh) = orient_rgb(img.into_raw(), w, h, o);
    image::RgbImage::from_raw(dw as u32, dh as u32, raw).expect("the oriented picture has its own size")
}

/// The orientation the merged picture is shown in: the Base's own, which the merged file carries.
pub fn of_base(base: &Path) -> u32 {
    storylight_ingest::orientation_of(base)
}

/// The orientation of merge `by`: its Base's (1 when the recipe is gone).
pub fn of_merge(by: &str) -> u32 {
    super::hdr::read_recipe(by).map_or(1, |(req, _)| of_base(&req.base))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3 wide, 2 high; each cell holds its own source position as x + 10 * y.
    const GRID: [u32; 6] = [0, 1, 2, 10, 11, 12];

    #[test]
    fn a_portrait_turn_swaps_the_size_and_every_orientation_agrees_with_its_point_map() {
        for o in 1..=8u32 {
            let (out, dw, dh) = orient_grid(&GRID, 3, 2, o);
            assert_eq!((dw, dh), oriented_dims(o, 3, 2), "orientation {o}");
            assert_eq!(out.len(), 6);
            for y in 0..2 {
                for x in 0..3 {
                    let (nx, ny) = oriented_point(o, 3, 2, x, y);
                    assert_eq!(out[ny * dw + nx], (x + 10 * y) as u32, "orientation {o}: source ({x}, {y}) lands on ({nx}, {ny})");
                }
            }
        }
        assert_eq!(oriented_dims(6, 3, 2), (2, 3));
        assert_eq!(oriented_dims(1, 3, 2), (3, 2));
    }

    /// A camera held upright (6: the top of the picture is the sensor's left side) puts the sensor's top-left corner at the
    /// picture's top-right.
    #[test]
    fn a_ninety_clockwise_turn_puts_the_sensors_top_left_at_the_top_right() {
        let (out, dw, _) = orient_grid(&GRID, 3, 2, 6);
        assert_eq!(out[dw - 1], 0, "{out:?}");
        let (out8, _, _) = orient_grid(&GRID, 3, 2, 8);
        assert_eq!(out8[0], 2, "270 clockwise: the sensor's top-right is at the top-left");
    }

    #[test]
    fn rgb_and_images_are_turned_like_the_grid() {
        let mut img = image::RgbImage::new(3, 2);
        img.put_pixel(2, 0, image::Rgb([9, 8, 7]));
        let turned = orient_image(img, 6);
        assert_eq!((turned.width(), turned.height()), (2, 3));
        let (nx, ny) = oriented_point(6, 3, 2, 2, 0);
        assert_eq!(turned.get_pixel(nx as u32, ny as u32).0, [9, 8, 7]);
        let (rgb, w, h) = orient_rgb(vec![1, 2, 3, 4, 5, 6], 2, 1, 6);
        assert_eq!((w, h, rgb), (1, 2, vec![1, 2, 3, 4, 5, 6]));
    }
}

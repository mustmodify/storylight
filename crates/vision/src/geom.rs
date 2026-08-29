//! Boxes, non-maximum suppression, and the image-to-model-input mappings the
//! detectors share.

use image::{imageops, RgbImage};

/// An axis-aligned box in pixels of the original image: (x1, y1) top-left,
/// (x2, y2) bottom-right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BBox {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl BBox {
    pub fn from_cxcywh(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        BBox { x1: cx - w / 2.0, y1: cy - h / 2.0, x2: cx + w / 2.0, y2: cy + h / 2.0 }
    }
    pub fn width(&self) -> f32 {
        (self.x2 - self.x1).max(0.0)
    }
    pub fn height(&self) -> f32 {
        (self.y2 - self.y1).max(0.0)
    }
    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }
    /// Clip to an image of `w` x `h`.
    pub fn clamp(self, w: f32, h: f32) -> Self {
        BBox { x1: self.x1.clamp(0.0, w), y1: self.y1.clamp(0.0, h), x2: self.x2.clamp(0.0, w), y2: self.y2.clamp(0.0, h) }
    }
}

/// Intersection over union; 0 when either box is empty.
pub fn iou(a: &BBox, b: &BBox) -> f32 {
    let ix = (a.x2.min(b.x2) - a.x1.max(b.x1)).max(0.0);
    let iy = (a.y2.min(b.y2) - a.y1.max(b.y1)).max(0.0);
    let inter = ix * iy;
    let union = a.area() + b.area() - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// One detection: a box, a confidence in 0..1, and (faces only) the five
/// YuNet landmarks: right eye, left eye, nose tip, right and left mouth corner
/// (the subject's right/left).
#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    pub bbox: BBox,
    pub score: f32,
    pub landmarks: Option<[(f32, f32); 5]>,
}

/// Greedy non-maximum suppression: keep the highest-scoring box, drop every
/// remaining box overlapping it by more than `iou_threshold`, repeat. Returns
/// the kept detections, best first.
pub fn nms(mut dets: Vec<Detection>, iou_threshold: f32) -> Vec<Detection> {
    dets.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut keep: Vec<Detection> = Vec::with_capacity(dets.len());
    for d in dets {
        if keep.iter().all(|k| iou(&k.bbox, &d.bbox) <= iou_threshold) {
            keep.push(d);
        }
    }
    keep
}

/// How an image was fitted into a model's square input: scaled by `scale`
/// and placed at (`pad_x`, `pad_y`). Maps model-input pixels back to image
/// pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub scale_x: f32,
    pub scale_y: f32,
    pub pad_x: f32,
    pub pad_y: f32,
}

impl Fit {
    pub fn to_image(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.pad_x) / self.scale_x, (y - self.pad_y) / self.scale_y)
    }
    pub fn box_to_image(&self, b: BBox) -> BBox {
        let (x1, y1) = self.to_image(b.x1, b.y1);
        let (x2, y2) = self.to_image(b.x2, b.y2);
        BBox { x1, y1, x2, y2 }
    }
}

/// Where the padding goes when the aspect ratio is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pad {
    /// Image centred, padding split on both sides (Ultralytics' letterbox).
    Centre,
    /// Image at the top-left, padding right and bottom (OpenCV's YuNet wrapper).
    TopLeft,
}

/// Fit `img` into a `w` x `h` canvas filled with `fill`, keeping the aspect
/// ratio. Returns the canvas and the mapping back.
pub fn letterbox(img: &RgbImage, w: u32, h: u32, pad: Pad, fill: [u8; 3]) -> (RgbImage, Fit) {
    let s = (w as f32 / img.width() as f32).min(h as f32 / img.height() as f32);
    let nw = ((img.width() as f32 * s).round() as u32).clamp(1, w);
    let nh = ((img.height() as f32 * s).round() as u32).clamp(1, h);
    let resized = imageops::resize(img, nw, nh, imageops::FilterType::Triangle);
    let (px, py) = match pad {
        Pad::Centre => ((w - nw) / 2, (h - nh) / 2),
        Pad::TopLeft => (0, 0),
    };
    let mut canvas = RgbImage::from_pixel(w, h, image::Rgb(fill));
    imageops::replace(&mut canvas, &resized, px as i64, py as i64);
    let fit = Fit {
        scale_x: nw as f32 / img.width() as f32,
        scale_y: nh as f32 / img.height() as f32,
        pad_x: px as f32,
        pad_y: py as f32,
    };
    (canvas, fit)
}

/// Stretch `img` to exactly `w` x `h` (RT-DETR's preprocessing ignores the
/// aspect ratio).
pub fn stretch(img: &RgbImage, w: u32, h: u32) -> (RgbImage, Fit) {
    let resized = imageops::resize(img, w, h, imageops::FilterType::Triangle);
    let fit = Fit {
        scale_x: w as f32 / img.width() as f32,
        scale_y: h as f32 / img.height() as f32,
        pad_x: 0.0,
        pad_y: 0.0,
    };
    (resized, fit)
}

/// Channel order for [`to_nchw`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channels {
    Rgb,
    Bgr,
}

/// An RGB image as a planar `[1, 3, h, w]` f32 tensor, each value
/// `pixel * scale`.
pub fn to_nchw(img: &RgbImage, order: Channels, scale: f32) -> Vec<f32> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let plane = w * h;
    let mut out = vec![0f32; 3 * plane];
    for (i, p) in img.pixels().enumerate() {
        let [r, g, b] = p.0;
        let (c0, c2) = match order {
            Channels::Rgb => (r, b),
            Channels::Bgr => (b, r),
        };
        out[i] = c0 as f32 * scale;
        out[plane + i] = g as f32 * scale;
        out[2 * plane + i] = c2 as f32 * scale;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn det(x1: f32, y1: f32, x2: f32, y2: f32, score: f32) -> Detection {
        Detection { bbox: BBox { x1, y1, x2, y2 }, score, landmarks: None }
    }

    #[test]
    fn iou_of_identical_disjoint_and_half_overlapping_boxes() {
        let a = BBox { x1: 0.0, y1: 0.0, x2: 10.0, y2: 10.0 };
        assert_eq!(iou(&a, &a), 1.0);
        assert_eq!(iou(&a, &BBox { x1: 20.0, y1: 0.0, x2: 30.0, y2: 10.0 }), 0.0);
        // Overlap 5x10 = 50; union 100 + 100 - 50 = 150.
        let b = BBox { x1: 5.0, y1: 0.0, x2: 15.0, y2: 10.0 };
        assert!((iou(&a, &b) - 50.0 / 150.0).abs() < 1e-6);
    }

    #[test]
    fn nms_keeps_the_best_of_each_cluster_and_separate_boxes() {
        let dets = vec![
            det(0.0, 0.0, 10.0, 10.0, 0.8),
            det(1.0, 1.0, 11.0, 11.0, 0.9), // overlaps the first (IoU ~0.68), scores higher
            det(50.0, 50.0, 60.0, 60.0, 0.5), // separate
            det(0.5, 0.0, 10.5, 10.0, 0.7), // overlaps both of the first two
        ];
        let kept = nms(dets, 0.45);
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert_eq!(kept[0].score, 0.9);
        assert_eq!(kept[1].score, 0.5);
    }

    #[test]
    fn nms_threshold_is_exclusive_of_lower_overlaps() {
        // IoU 1/3: kept at threshold 0.45, suppressed at 0.3.
        let dets = vec![det(0.0, 0.0, 10.0, 10.0, 0.9), det(5.0, 0.0, 15.0, 10.0, 0.8)];
        assert_eq!(nms(dets.clone(), 0.45).len(), 2);
        assert_eq!(nms(dets, 0.3).len(), 1);
    }

    #[test]
    fn centre_letterbox_maps_back_to_image_pixels() {
        // 400x200 into 100x100: scale 0.25, image 100x50 at y = 25.
        let img = RgbImage::from_pixel(400, 200, image::Rgb([255, 0, 0]));
        let (canvas, fit) = letterbox(&img, 100, 100, Pad::Centre, [114, 114, 114]);
        assert_eq!(fit.pad_y, 25.0);
        assert_eq!(fit.pad_x, 0.0);
        assert_eq!(canvas.get_pixel(50, 10).0, [114, 114, 114]);
        assert_eq!(canvas.get_pixel(50, 50).0, [255, 0, 0]);
        let (x, y) = fit.to_image(50.0, 50.0);
        assert!((x - 200.0).abs() < 1e-3 && (y - 100.0).abs() < 1e-3, "{x},{y}");
    }

    #[test]
    fn top_left_letterbox_pads_right_and_bottom() {
        let img = RgbImage::from_pixel(200, 400, image::Rgb([0, 255, 0]));
        let (canvas, fit) = letterbox(&img, 64, 64, Pad::TopLeft, [0, 0, 0]);
        assert_eq!((fit.pad_x, fit.pad_y), (0.0, 0.0));
        assert_eq!(canvas.get_pixel(0, 0).0, [0, 255, 0]);
        assert_eq!(canvas.get_pixel(63, 0).0, [0, 0, 0]);
        let (x, y) = fit.to_image(32.0, 64.0);
        assert!((x - 200.0).abs() < 1e-3 && (y - 400.0).abs() < 1e-3, "{x},{y}");
    }

    #[test]
    fn nchw_is_planar_and_honours_channel_order() {
        let mut img = RgbImage::new(2, 1);
        img.put_pixel(0, 0, image::Rgb([10, 20, 30]));
        img.put_pixel(1, 0, image::Rgb([40, 50, 60]));
        assert_eq!(to_nchw(&img, Channels::Rgb, 1.0), vec![10.0, 40.0, 20.0, 50.0, 30.0, 60.0]);
        assert_eq!(to_nchw(&img, Channels::Bgr, 0.5), vec![15.0, 30.0, 10.0, 25.0, 5.0, 20.0]);
    }
}

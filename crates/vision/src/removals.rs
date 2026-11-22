//! The spots of Remove (#913): what the user drew, as pictures-fractions the crop and rotation cannot move, turned into masks, and the
//! fills of a whole list of them, kept between runs.
//!
//! A spot is a circle (centre, radius) or a brush stroke (points, size), each with a feather. Coordinates are fractions of the picture
//! (x of its width, y of its height); radius and size are fractions of its long edge. The spots are an ORDERED list: a later spot fills
//! over an earlier one's result, so it sees the picture with the earlier fills on it.
//!
//! [`Remover::run`] fills the list in order and keeps every fill under a key that is made of the pixels under the spot's window (with the
//! earlier fills on them), the spots before it and its own geometry. Moving, resizing or deleting spot k reruns spot k and the ones after
//! it, and nothing else; running the same list again runs nothing. The model is never asked twice for what it has answered.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{bail, Result};
use image::{GrayImage, RgbImage};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::remove::{fill, Filled, Filler, SpotMask, Window};

/// The most spots one photo holds: a person's dust and blemishes fit, and the list is cached and filled in order.
pub const MAX_SPOTS: usize = 64;
/// The largest radius (or brush size) of a spot, a fraction of the long edge: the fill window is 512 px, a bigger hole is not a spot.
pub const MAX_RADIUS: f32 = 0.5;
/// The most points one brush stroke keeps.
pub const MAX_BRUSH_POINTS: usize = 512;

/// What a spot is.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Circle { cx: f32, cy: f32, r: f32 },
    Brush { points: Vec<(f32, f32)>, size: f32 },
}

/// One spot: a shape and the feather of its paste edge (0..100, as the other feathers: 100 is half the spot's radius of soft edge).
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    pub shape: Shape,
    pub feather: f32,
}

impl Spot {
    /// The spot from its JSON (`{"kind":"circle","cx","cy","r","feather"}` or `{"kind":"brush","points":[[x,y],..],"size","feather"}`).
    pub fn from_json(v: &Value) -> Result<Spot> {
        let num = |k: &str| v.get(k).and_then(Value::as_f64).map(|x| x as f32);
        let feather = num("feather").unwrap_or(20.0).clamp(0.0, 100.0);
        let shape = match v.get("kind").and_then(Value::as_str) {
            Some("circle") => {
                let (Some(cx), Some(cy), Some(r)) = (num("cx"), num("cy"), num("r")) else { bail!("a circle needs cx, cy and r") };
                Shape::Circle { cx, cy, r }
            }
            Some("brush") => {
                let size = num("size").ok_or_else(|| anyhow::anyhow!("a brush stroke needs a size"))?;
                let pts = v.get("points").and_then(Value::as_array).ok_or_else(|| anyhow::anyhow!("a brush stroke needs points"))?;
                let points: Vec<(f32, f32)> = pts
                    .iter()
                    .map(|p| match (p.get(0).and_then(Value::as_f64), p.get(1).and_then(Value::as_f64)) {
                        (Some(x), Some(y)) => Ok((x as f32, y as f32)),
                        _ => bail!("a brush point is [x, y]"),
                    })
                    .collect::<Result<_>>()?;
                if points.is_empty() {
                    bail!("a brush stroke has no points");
                }
                Shape::Brush { points, size }
            }
            other => bail!("a spot's kind is circle or brush, not {other:?}"),
        };
        Ok(Spot { shape, feather })
    }

    pub fn to_json(&self) -> Value {
        match &self.shape {
            Shape::Circle { cx, cy, r } => json!({ "kind": "circle", "cx": cx, "cy": cy, "r": r, "feather": self.feather }),
            Shape::Brush { points, size } => json!({ "kind": "brush", "points": points.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>(), "size": size, "feather": self.feather }),
        }
    }

    /// The spot as it is stored: checked and rounded. Positions are fractions of the picture's own edges (x of the width, y of the height, 0 to 1,
    /// a stroke may run off by nothing), the radius and the stroke size fractions of the long edge (above 0, at most [`MAX_RADIUS`]), all kept to six
    /// decimals so a stored spot is the same on every read and in the cache key. An error says what is wrong in words.
    pub fn normalised(&self) -> Result<Spot> {
        let r6 = |x: f32| ((x as f64 * 1e6).round() / 1e6) as f32;
        let pos = |name: &str, x: f32| -> Result<f32> {
            if !x.is_finite() || !(0.0..=1.0).contains(&x) {
                bail!("{name} is a fraction of the picture, 0 to 1, not {x}");
            }
            Ok(r6(x))
        };
        let size = |name: &str, x: f32| -> Result<f32> {
            if !x.is_finite() || x <= 0.0 || x > MAX_RADIUS {
                bail!("{name} is a fraction of the long edge, above 0 and at most {MAX_RADIUS}, not {x}");
            }
            Ok(r6(x))
        };
        let shape = match &self.shape {
            Shape::Circle { cx, cy, r } => Shape::Circle { cx: pos("cx", *cx)?, cy: pos("cy", *cy)?, r: size("r", *r)? },
            Shape::Brush { points, size: sz } => {
                if points.is_empty() || points.len() > MAX_BRUSH_POINTS {
                    bail!("a brush stroke has 1 to {MAX_BRUSH_POINTS} points, not {}", points.len());
                }
                let pts = points.iter().map(|(x, y)| Ok((pos("a point's x", *x)?, pos("a point's y", *y)?))).collect::<Result<Vec<_>>>()?;
                Shape::Brush { points: pts, size: size("size", *sz)? }
            }
        };
        if !self.feather.is_finite() {
            bail!("feather is 0 to 100");
        }
        Ok(Spot { shape, feather: r6(self.feather.clamp(0.0, 100.0)) })
    }

    /// The spot's own bytes, for a cache key.
    pub fn key_bytes(&self) -> Vec<u8> {
        let mut b = Vec::new();
        let mut f = |x: f32| b.extend_from_slice(&x.to_bits().to_le_bytes());
        f(self.feather);
        match &self.shape {
            Shape::Circle { cx, cy, r } => {
                f(1.0);
                f(*cx);
                f(*cy);
                f(*r);
            }
            Shape::Brush { points, size } => {
                f(2.0);
                f(*size);
                for (x, y) in points {
                    f(*x);
                    f(*y);
                }
            }
        }
        b
    }

    /// The spot's radius, px, in a `w` x `h` picture.
    fn radius_px(&self, w: u32, h: u32) -> f32 {
        let long = w.max(h) as f32;
        match &self.shape {
            Shape::Circle { r, .. } => r * long,
            Shape::Brush { size, .. } => size * long / 2.0,
        }
    }

    /// The spot's mask in a `w` x `h` picture, cut to its box (clipped to the picture); `None` where nothing of it is inside.
    pub fn rasterize(&self, w: u32, h: u32) -> Option<SpotMask> {
        let rad = self.radius_px(w, h).max(0.5);
        let pts: Vec<(f32, f32)> = match &self.shape {
            Shape::Circle { cx, cy, .. } => vec![(cx * w as f32, cy * h as f32)],
            Shape::Brush { points, .. } => points.iter().map(|(x, y)| (x * w as f32, y * h as f32)).collect(),
        };
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in &pts {
            x0 = x0.min(*x);
            y0 = y0.min(*y);
            x1 = x1.max(*x);
            y1 = y1.max(*y);
        }
        let (bx0, by0) = ((x0 - rad).floor().max(0.0), (y0 - rad).floor().max(0.0));
        let (bx1, by1) = ((x1 + rad).ceil().min(w as f32 - 1.0), (y1 + rad).ceil().min(h as f32 - 1.0));
        if bx1 < bx0 || by1 < by0 {
            return None;
        }
        let (ox, oy) = (bx0 as u32, by0 as u32);
        let (mw, mh) = (bx1 as u32 - ox + 1, by1 as u32 - oy + 1);
        let mut img = GrayImage::new(mw, mh);
        let mut any = false;
        let mut seg = |a: (f32, f32), b: (f32, f32)| {
            let (sx0, sy0) = ((a.0.min(b.0) - rad).floor().max(ox as f32) as u32, (a.1.min(b.1) - rad).floor().max(oy as f32) as u32);
            let (sx1, sy1) = ((a.0.max(b.0) + rad).ceil().min((ox + mw - 1) as f32) as u32, (a.1.max(b.1) + rad).ceil().min((oy + mh - 1) as f32) as u32);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len2 = dx * dx + dy * dy;
            for y in sy0..=sy1 {
                for x in sx0..=sx1 {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let t = if len2 > 0.0 { (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                    let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
                    if (px - qx).powi(2) + (py - qy).powi(2) <= rad * rad {
                        img.put_pixel(x - ox, y - oy, image::Luma([255]));
                        any = true;
                    }
                }
            }
        };
        if pts.len() == 1 {
            seg(pts[0], pts[0]);
        }
        for p in pts.windows(2) {
            seg(p[0], p[1]);
        }
        any.then_some(SpotMask { x: ox, y: oy, img })
    }

    /// The feather of the paste edge in px at the picture's scale.
    pub fn feather_px(&self, w: u32, h: u32) -> f32 {
        self.feather / 100.0 * self.radius_px(w, h) * 0.5
    }
}

/// The fills of a list of spots, kept between runs.
#[derive(Default)]
pub struct Remover {
    cache: HashMap<[u8; 32], Option<Arc<Filled>>>,
    /// How many times the model has been asked, over this remover's life.
    pub model_runs: usize,
    /// How many fills came from the store instead of the model.
    pub store_hits: usize,
    /// The model's name and version, part of every key: a different model makes different fills, so nothing made by another is reused.
    model: String,
    store: Option<Box<dyn FillStore>>,
}

/// Where fills are kept between sessions (the app's cache folder). Keys are the remover's own 32-byte keys, which already say which
/// source pixels, spot, window and earlier fills (and, with [`Remover::with_model`], which model) a fill is for.
pub trait FillStore: Send {
    fn get(&self, key: &[u8; 32]) -> Option<Option<Filled>>;
    fn put(&self, key: &[u8; 32], fill: &Option<Filled>);
}

impl Remover {
    pub fn new() -> Self {
        Self::default()
    }

    /// A remover whose keys belong to `model` (its name and version): fills another model made are never reused.
    pub fn with_model(model: &str) -> Self {
        Remover { model: model.to_string(), ..Self::default() }
    }

    /// Keep the fills in `store` too: a miss in memory asks it before the model, and a fill the model made is put in it.
    pub fn set_store(&mut self, store: Box<dyn FillStore>) {
        self.store = Some(store);
    }

    /// Fill `spots` in order in a `w` x `h` picture. `source(window)` is the photo's pixels for a window, without any fill on them. Returns
    /// each spot's fill (`None` for a spot with nothing inside the picture), in order; the caller writes them over the photo in that order
    /// ([`Filled::apply`]). A fill whose key is already held is not run again; keys not used by this run are dropped.
    pub fn run(&mut self, filler: &mut dyn Filler, w: u32, h: u32, spots: &[Spot], source: &mut dyn FnMut(Window) -> Result<RgbImage>) -> Result<Vec<Option<Arc<Filled>>>> {
        let mut out: Vec<Option<Arc<Filled>>> = Vec::with_capacity(spots.len());
        let mut used: Vec<[u8; 32]> = Vec::new();
        let mut chain: [u8; 32] = Sha256::digest(self.model.as_bytes()).into();
        for spot in spots {
            let Some(mask) = spot.rasterize(w, h) else {
                out.push(None);
                continue;
            };
            let Some(win) = crate::remove::plan_window(w, h, (mask.x, mask.y, mask.x + mask.img.width() - 1, mask.y + mask.img.height() - 1)) else {
                out.push(None);
                continue;
            };
            // The window as the earlier fills left it.
            let mut crop = source(win)?;
            for f in out.iter().flatten() {
                f.apply_into(&mut crop, win.x, win.y);
            }
            let mut h256 = Sha256::new();
            h256.update(chain);
            h256.update(spot.key_bytes());
            h256.update(win.x.to_le_bytes());
            h256.update(win.y.to_le_bytes());
            h256.update(win.size.to_le_bytes());
            h256.update(crop.as_raw());
            let key: [u8; 32] = h256.finalize().into();
            chain = key;
            used.push(key);
            let hit = self.cache.get(&key).cloned();
            let from_store = if hit.is_none() { self.store.as_ref().and_then(|s| s.get(&key)) } else { None };
            let filled = match (hit, from_store) {
                (Some(f), _) => f,
                (None, Some(f)) => {
                    self.store_hits += 1;
                    let f = f.map(Arc::new);
                    self.cache.insert(key, f.clone());
                    f
                }
                (None, None) => {
                    let mut runs = 0usize;
                    let mut counting = Counting { inner: filler, runs: &mut runs };
                    let f = fill(&mut counting, w, h, &mask, spot.feather_px(w, h), &mut |_| Ok(crop.clone()))?.map(Arc::new);
                    self.model_runs += runs;
                    self.cache.insert(key, f.clone());
                    if let Some(store) = &self.store {
                        store.put(&key, &f.as_deref().cloned());
                    }
                    f
                }
            };
            out.push(filled);
        }
        self.cache.retain(|k, _| used.contains(k));
        Ok(out)
    }
}

struct Counting<'a> {
    inner: &'a mut dyn Filler,
    runs: &'a mut usize,
}

impl Filler for Counting<'_> {
    fn fill_512(&mut self, image: &RgbImage, mask: &GrayImage) -> Result<RgbImage> {
        *self.runs += 1;
        self.inner.fill_512(image, mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for the model: paints every masked pixel one colour, so a test can see exactly what was filled.
    struct Paint(image::Rgb<u8>);
    impl Filler for Paint {
        fn fill_512(&mut self, image: &RgbImage, mask: &GrayImage) -> Result<RgbImage> {
            let mut o = image.clone();
            for (x, y, p) in mask.enumerate_pixels() {
                if p.0[0] > 127 {
                    o.put_pixel(x, y, self.0);
                }
            }
            Ok(o)
        }
    }

    fn photo(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, 120]))
    }

    fn circle(cx: f32, cy: f32, r: f32) -> Spot {
        Spot { shape: Shape::Circle { cx, cy, r }, feather: 20.0 }
    }

    #[test]
    fn a_stored_spot_is_checked_and_kept_to_six_decimals() {
        let s = Spot::from_json(&json!({"kind":"circle","cx":0.123456789,"cy":0.5,"r":0.0123456789,"feather":33.3333333})).unwrap().normalised().unwrap();
        assert_eq!(s.shape, Shape::Circle { cx: 0.123457, cy: 0.5, r: 0.012346 });
        assert_eq!(s.normalised().unwrap(), s, "normalising twice changes nothing");
        assert_eq!(Spot::from_json(&s.to_json()).unwrap().normalised().unwrap(), s, "a JSON round trip changes nothing");
        for bad in [json!({"kind":"circle","cx":1.2,"cy":0.5,"r":0.01}), json!({"kind":"circle","cx":0.5,"cy":-0.1,"r":0.01}),
            json!({"kind":"circle","cx":0.5,"cy":0.5,"r":0.0}), json!({"kind":"circle","cx":0.5,"cy":0.5,"r":0.6}),
            json!({"kind":"brush","points":[],"size":0.01}), json!({"kind":"brush","points":[[0.5,2.0]],"size":0.01}),
            json!({"kind":"brush","points":[[0.5,0.5]],"size":0.0})] {
            let spot = Spot::from_json(&bad);
            assert!(spot.is_err() || spot.unwrap().normalised().is_err(), "{bad} is refused");
        }
        let too_many: Vec<(f32, f32)> = (0..=MAX_BRUSH_POINTS).map(|i| (0.5, i as f32 / 1000.0)).collect();
        assert!(Spot { shape: Shape::Brush { points: too_many, size: 0.01 }, feather: 20.0 }.normalised().is_err());
        assert_eq!(circle(0.5, 0.5, 0.01).normalised().unwrap().feather, 20.0);
        assert_eq!(Spot { shape: Shape::Circle { cx: 0.5, cy: 0.5, r: 0.01 }, feather: 250.0 }.normalised().unwrap().feather, 100.0, "a feather is held to 0..100");
    }

    fn src(p: &RgbImage) -> impl FnMut(Window) -> Result<RgbImage> + '_ {
        move |w| Ok(image::imageops::crop_imm(p, w.x, w.y, w.size, w.size).to_image())
    }

    #[test]
    fn a_circle_and_a_brush_stroke_rasterize_to_their_shapes_in_picture_fractions() {
        let c = circle(0.5, 0.5, 0.01).rasterize(2000, 1000).unwrap();
        // radius 0.01 of the long edge (2000) = 20 px, centred at (1000, 500)
        assert_eq!((c.x, c.y), (980, 480));
        assert_eq!(c.img.get_pixel(20, 20).0[0], 255);
        assert_eq!(c.img.get_pixel(0, 0).0[0], 0, "the box's corner is outside the circle");
        let b = Spot { shape: Shape::Brush { points: vec![(0.1, 0.5), (0.3, 0.5)], size: 0.01 }, feather: 0.0 }.rasterize(2000, 1000).unwrap();
        assert_eq!((b.img.width(), b.img.height()), (421, 21), "a 400 px stroke, size 0.01 of the 2000 px edge = 20 px thick, ends rounded: 420 by 20, plus the pixel");
        assert_eq!(b.img.get_pixel(210, 10).0[0], 255);
        assert_eq!(b.img.get_pixel(0, 0).0[0], 0, "the end is rounded, not square");
        assert!(circle(2.0, 2.0, 0.01).rasterize(100, 100).is_none(), "a spot off the picture is nothing");
    }

    #[test]
    fn a_spot_survives_its_json() {
        let s = Spot { shape: Shape::Brush { points: vec![(0.25, 0.5), (0.5, 0.75)], size: 0.02 }, feather: 40.0 };
        assert_eq!(Spot::from_json(&s.to_json()).unwrap(), s);
        let c = circle(0.1, 0.2, 0.03);
        assert_eq!(Spot::from_json(&c.to_json()).unwrap(), c);
        assert!(Spot::from_json(&json!({"kind": "square"})).is_err());
        assert!(Spot::from_json(&json!({"kind": "brush", "size": 0.1, "points": []})).is_err());
    }

    #[test]
    fn the_fill_stays_inside_its_window_and_the_paste_has_no_seam_at_the_window_edge() {
        let p = photo(1600, 1000);
        let mut r = Remover::new();
        let fills = r.run(&mut Paint(image::Rgb([250, 0, 0])), 1600, 1000, &[circle(0.5, 0.5, 0.01)], &mut src(&p)).unwrap();
        let f = fills[0].as_ref().unwrap();
        let w = f.window;
        let s = w.size as usize;
        for i in 0..s {
            assert_eq!(f.alpha[i], 0.0, "top edge");
            assert_eq!(f.alpha[(s - 1) * s + i], 0.0, "bottom edge");
            assert_eq!(f.alpha[i * s], 0.0, "left edge");
            assert_eq!(f.alpha[i * s + s - 1], 0.0, "right edge");
        }
        let mut out = p.clone();
        f.apply(&mut out);
        assert_eq!(out.get_pixel(800, 500).0, [250, 0, 0], "the spot is painted");
        for (x, y) in [(10, 10), (1590, 990), (w.x.saturating_sub(1), 500), (w.x + w.size, 500)] {
            assert_eq!(out.get_pixel(x, y), p.get_pixel(x, y), "outside the window the photo is untouched ({x},{y})");
        }
    }

    #[test]
    fn running_the_same_list_again_asks_the_model_for_nothing_and_moving_one_spot_reruns_it_and_the_ones_after() {
        let p = photo(1600, 1000);
        let mut r = Remover::new();
        let mut m = Paint(image::Rgb([250, 0, 0]));
        let list = vec![circle(0.2, 0.3, 0.01), circle(0.5, 0.5, 0.01), circle(0.8, 0.7, 0.01)];
        r.run(&mut m, 1600, 1000, &list, &mut src(&p)).unwrap();
        assert_eq!(r.model_runs, 3);
        r.run(&mut m, 1600, 1000, &list, &mut src(&p)).unwrap();
        assert_eq!(r.model_runs, 3, "the same list: nothing runs");
        let mut moved = list.clone();
        moved[1] = circle(0.52, 0.5, 0.01);
        r.run(&mut m, 1600, 1000, &moved, &mut src(&p)).unwrap();
        assert_eq!(r.model_runs, 5, "the moved spot and the one after it ran, the one before did not");
        r.run(&mut m, 1600, 1000, &moved[..2], &mut src(&p)).unwrap();
        assert_eq!(r.model_runs, 5, "deleting the last spot runs nothing");
        r.run(&mut m, 1600, 1000, &moved[1..], &mut src(&p)).unwrap();
        assert_eq!(r.model_runs, 7, "deleting the first reruns the rest");
    }

    /// A store in memory, for the tests of what a remover keeps between sessions.
    struct MemStore(std::sync::Arc<std::sync::Mutex<HashMap<[u8; 32], Option<Filled>>>>);
    impl FillStore for MemStore {
        fn get(&self, key: &[u8; 32]) -> Option<Option<Filled>> {
            self.0.lock().unwrap().get(key).cloned()
        }
        fn put(&self, key: &[u8; 32], fill: &Option<Filled>) {
            self.0.lock().unwrap().insert(*key, fill.clone());
        }
    }

    /// #913 3b-2b-ii: fills kept in a store outlive the remover: a new remover (a new session) with the same photo and list asks the model
    /// for nothing; a list with one more spot runs the model once; and a different model never reuses what another made.
    #[test]
    fn a_new_remover_with_the_same_store_asks_the_model_for_nothing_and_another_model_starts_over() {
        let p = photo(1600, 1000);
        let store = std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));
        let list = [circle(0.3, 0.5, 0.01), circle(0.6, 0.5, 0.01)];
        let mut m = Paint(image::Rgb([250, 0, 0]));
        let mut first = Remover::with_model("lama-1");
        first.set_store(Box::new(MemStore(store.clone())));
        let made = first.run(&mut m, 1600, 1000, &list, &mut src(&p)).unwrap();
        assert_eq!((first.model_runs, first.store_hits), (2, 0));
        assert_eq!(store.lock().unwrap().len(), 2, "both fills were kept");

        let mut again = Remover::with_model("lama-1");
        again.set_store(Box::new(MemStore(store.clone())));
        let got = again.run(&mut m, 1600, 1000, &list, &mut src(&p)).unwrap();
        assert_eq!((again.model_runs, again.store_hits), (0, 2), "a new session takes both from the store");
        assert_eq!(got.iter().map(|f| f.as_deref().cloned()).collect::<Vec<_>>(), made.iter().map(|f| f.as_deref().cloned()).collect::<Vec<_>>(), "and they are the same fills");

        let mut more = Remover::with_model("lama-1");
        more.set_store(Box::new(MemStore(store.clone())));
        let three = [list[0].clone(), list[1].clone(), circle(0.8, 0.5, 0.01)];
        more.run(&mut m, 1600, 1000, &three, &mut src(&p)).unwrap();
        assert_eq!((more.model_runs, more.store_hits), (1, 2), "one more spot runs the model once");

        let mut other = Remover::with_model("lama-2");
        other.set_store(Box::new(MemStore(store.clone())));
        other.run(&mut m, 1600, 1000, &list, &mut src(&p)).unwrap();
        assert_eq!((other.model_runs, other.store_hits), (2, 0), "a different model's fills are not reused");
    }

    #[test]
    fn a_fill_survives_its_file_form_and_a_torn_file_is_a_miss() {
        let p = photo(1600, 1000);
        let mut r = Remover::new();
        let f = r.run(&mut Paint(image::Rgb([250, 0, 0])), 1600, 1000, &[circle(0.5, 0.5, 0.01)], &mut src(&p)).unwrap().remove(0).map(|a| (*a).clone());
        let bytes = crate::remove::fill_to_bytes(&f);
        assert_eq!(crate::remove::fill_from_bytes(&bytes), Some(f.clone()));
        assert_eq!(crate::remove::fill_from_bytes(&crate::remove::fill_to_bytes(&None)), Some(None), "a spot with nothing to fill is a record too");
        assert_eq!(crate::remove::fill_from_bytes(&bytes[..bytes.len() - 1]), None, "torn");
        assert_eq!(crate::remove::fill_from_bytes(b"not a fill at all, but long enough to have a header"), None, "foreign");
        assert_eq!(crate::remove::fill_from_bytes(&[]), None);
    }

    #[test]
    fn a_later_spot_sees_the_earlier_spots_fill() {
        let p = photo(1600, 1000);
        let mut r = Remover::new();
        // Two overlapping spots: the model gives back what it was given with its mask painted, so the second window shows the first's paint.
        struct Probe(Vec<bool>);
        impl Filler for Probe {
            fn fill_512(&mut self, image: &RgbImage, _mask: &GrayImage) -> Result<RgbImage> {
                self.0.push(image.pixels().any(|p| p.0 == [250, 0, 0]));
                Ok(RgbImage::from_pixel(512, 512, image::Rgb([250, 0, 0])))
            }
        }
        let mut pr = Probe(Vec::new());
        r.run(&mut pr, 1600, 1000, &[circle(0.5, 0.5, 0.01), circle(0.51, 0.5, 0.01)], &mut src(&p)).unwrap();
        assert_eq!(pr.0, vec![false, true], "the first sees the photo, the second sees the first's fill");
    }

    /// The model on a dust spot: a smooth gradient with a dark disc on it comes back as the gradient, and nothing outside the window moved. Runs on the
    /// CPU, so it is the same on every machine; skipped (printed) without the file, which `STORYLIGHT_LAMA_DML` or the models folder gives.
    #[test]
    fn a_dust_spot_on_a_smooth_gradient_is_removed_with_no_seam() {
        use crate::provider::{OpenOptions, Want};
        let dirs = [std::env::var("STORYLIGHT_LAMA_DML").ok().map(std::path::PathBuf::from), std::env::var("STORYLIGHT_MODELS").ok().map(|d| std::path::Path::new(&d).join(crate::remove::FILE)), Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models").join(crate::remove::FILE))];
        let Some(file) = dirs.into_iter().flatten().find(|f| f.exists()) else {
            eprintln!("skipped: {} not found (set STORYLIGHT_LAMA_DML)", crate::remove::FILE);
            return;
        };
        let mut lama = crate::remove::Lama::open(&file, Want::Cpu, OpenOptions::default()).unwrap();
        let (w, h) = (1200u32, 800u32);
        let clean = RgbImage::from_fn(w, h, |x, y| image::Rgb([(60 + x * 120 / w) as u8, (90 + y * 100 / h) as u8, (140 - x * 40 / w) as u8]));
        let mut dusty = clean.clone();
        let (cx, cy, r) = (600.0f32, 400.0f32, 10.0f32);
        for y in 0..h {
            for x in 0..w {
                if ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() <= r {
                    let p = dusty.get_pixel_mut(x, y);
                    for c in 0..3 {
                        p.0[c] = p.0[c].saturating_sub(60);
                    }
                }
            }
        }
        let spot = Spot { shape: Shape::Circle { cx: cx / w as f32, cy: cy / h as f32, r: r / w.max(h) as f32 }, feather: 20.0 };
        let mut rem = Remover::new();
        let fills = rem.run(&mut lama, w, h, &[spot], &mut |win| Ok(image::imageops::crop_imm(&dusty, win.x, win.y, win.size, win.size).to_image())).unwrap();
        let f = fills[0].as_ref().expect("a fill");
        let mut out = dusty.clone();
        f.apply(&mut out);
        let mut worst = 0i32;
        for y in 0..h {
            for x in 0..w {
                if ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() <= r + 2.0 {
                    for c in 0..3 {
                        worst = worst.max((i32::from(out.get_pixel(x, y).0[c]) - i32::from(clean.get_pixel(x, y).0[c])).abs());
                    }
                }
            }
        }
        eprintln!("dust: worst difference from the clean gradient inside the spot and its rim: {worst} of 255");
        assert!(worst <= 8, "the spot is gone: worst {worst}");
        let win = f.window;
        let mut moved = 0;
        for y in 0..h {
            for x in 0..w {
                let inside = x >= win.x && x < win.x + win.size && y >= win.y && y < win.y + win.size;
                if !inside && out.get_pixel(x, y) != dusty.get_pixel(x, y) {
                    moved += 1;
                }
            }
        }
        assert_eq!(moved, 0, "nothing outside the window changed");
        // no seam at the window's edge: the paste weight is zero there, so the fill's border pixels never reach the photo
        let s = win.size as usize;
        assert!((0..s).all(|i| f.alpha[i] == 0.0 && f.alpha[(s - 1) * s + i] == 0.0 && f.alpha[i * s] == 0.0 && f.alpha[i * s + s - 1] == 0.0));
    }
}

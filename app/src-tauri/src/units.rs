//! ONE unit system for places on a photo (#935; JW 2026-11-15: "the one unit system is PIXELS of the full-size photo (upright,
//! uncropped, top-left), not fractions. Sizes are in the same pixels, so a circle is rx = ry").
//!
//! Every Develop and MCP tool speaks full-size pixels: the photo as it is after its EXIF orientation (upright), before any crop
//! or turn the user made in Develop, x right and y down from the top-left corner, fractional values allowed. A size is in the same
//! pixels both ways. `units_convert` maps the other conventions a caller may hold into them and back:
//!
//! - **pixels**: the unit itself.
//! - **long-edge** (the AGENTS' unit, #1093; JW: "the longest dimension as 1.0 and then the short dimension would be a fraction of that"): x and y
//!   in units of the photo's LONG side, so on a 3:2 landscape x runs 0 to 1 and y 0 to 0.666667, on a portrait the other way round. A size is in
//!   the same unit both ways, so a circle is rx = ry. Every tool speaks it at the MCP boundary and nowhere else; inside the app is full-size pixels.
//! - **percent**: the same, 0 to 100.
//! - **image**: pixels in an image a tool returned, given the box (`left`, `top`) and `scale` that tool reported (image pixels per
//!   full-size pixel; 1 for a 100% crop).
//! - **cropped**: 0 to 1 across and down the view Develop shows after the user's crop and quarter-turns.
//!
//! How masks are STORED is not part of this: they keep their own stored form and are converted at the interface (`mask_to_stored`,
//! `mask_from_stored`), so the picture they select does not move.

use serde_json::{json, Map, Value};

// ---- exact pixels (#935; JW: "I want exactly that pixel, not the one above/below it") -----------------------------------
// Pixel i covers [i, i + 1) and its centre is i + 0.5, in EVERY system: a place is a point of the continuous plane, 0 to the photo's
// width across and 0 to its height down, and the pixel a place is in is its floor. Proportions are f64 and are given with 9 decimals (a
// pixel of a 50,000 px photo is 0.00002 of it). A size in whole pixels is rounded half up (never below 1); `exact` refuses a crop whose
// edges are not on whole pixels instead of rounding it.

/// The pixel a place is in (its floor); a place on the far edge belongs to no pixel of the photo.
pub fn pixel_of(x: f64) -> i64 {
    x.floor() as i64
}

/// The centre of pixel `i`.
pub fn pixel_centre(i: i64) -> f64 {
    i as f64 + 0.5
}

/// A size in pixels as whole pixels: half up, at least 1.
pub fn round_size(v: f64) -> u32 {
    ((v + 0.5).floor().max(1.0)).min(u32::MAX as f64) as u32
}

/// A proportion to 9 decimals.
pub fn round9(v: f64) -> f64 {
    (v * 1e9).round() / 1e9
}

/// A proportion of the photo (0..1 across, 0..1 down) in full-size pixels.
pub fn fractions_to_spot(f: Frame, x: f64, y: f64) -> [f64; 2] {
    [x * f.w, y * f.h]
}

/// A photo's upright size: the long side is the agents' 1.0 (#1093).
impl Frame {
    pub fn long(&self) -> f64 {
        self.w.max(self.h)
    }
    /// The frame in the agents' unit, for a reply and for refusals: "frame 1.0 x 0.666667, landscape".
    pub fn note(&self) -> String {
        let l = self.long();
        let shape = if self.w > self.h { "landscape" } else if self.h > self.w { "portrait" } else { "square" };
        format!("frame {:.6} x {:.6} (x across, y down; the long side is 1.0), {shape}", self.w / l, self.h / l)
    }
}

/// An agent's long-edge place or size in full-size pixels.
pub fn long_to_pixels(f: Frame, x: f64, y: f64) -> [f64; 2] {
    [x * f.long(), y * f.long()]
}

/// Full-size pixels in the agents' long-edge unit (9 decimals).
pub fn pixels_to_long(f: Frame, x: f64, y: f64) -> [f64; 2] {
    [round9(x / f.long()), round9(y / f.long())]
}

/// A crop box `[x1, y1, x2, y2]` in full-size pixels as the four insets the edit stores (left, top, right, bottom: 0..1 of the photo).
/// With `exact` the edges must be whole pixels; otherwise they are rounded to the nearest whole pixel (half up) so the crop holds a whole
/// number of pixels, whatever fraction the caller held.
pub fn crop_box_to_insets(f: Frame, b: [f64; 4], exact: bool) -> Result<[f64; 4], String> {
    if !b.iter().all(|v| v.is_finite()) || !(b[0] < b[2] && b[1] < b[3]) {
        return Err("crop_box is [x1, y1, x2, y2] in pixels of the full-size photo with x1 < x2 and y1 < y2.".into());
    }
    if b[0] < 0.0 || b[1] < 0.0 || b[2] > f.w || b[3] > f.h {
        return Err(format!("crop_box lies outside the photo ({} x {} pixels).", f.w, f.h));
    }
    let edge = |v: f64| -> Result<f64, String> {
        let r = (v + 0.5).floor();
        if exact && (v - r).abs() > 1e-4 {
            return Err(format!("crop_exact: {v} is not a whole pixel; give whole pixel edges, or leave crop_exact off to round to the nearest."));
        }
        Ok(r)
    };
    let (x1, y1, x2, y2) = (edge(b[0])?, edge(b[1])?, edge(b[2])?, edge(b[3])?);
    if x1 >= x2 || y1 >= y2 {
        return Err("the crop holds no whole pixel once rounded".into());
    }
    Ok([x1 / f.w, y1 / f.h, 1.0 - x2 / f.w, 1.0 - y2 / f.h])
}

/// The size a crop with these insets has in whole pixels (the same rule: half up), for a caller that reads the crop back.
pub fn crop_size(f: Frame, insets: [f64; 4]) -> (u32, u32) {
    (round_size(f.w * (1.0 - insets[0] - insets[2])), round_size(f.h * (1.0 - insets[1] - insets[3])))
}

/// A photo's upright full size, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub w: f64,
    pub h: f64,
}

/// The cropped view: the crop's insets (0..1 of the turned frame, as the edit stores them) and the user's clockwise quarter-turns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropView {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub quarters: i32,
}

/// A way of writing a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Space {
    Pixels,
    /// The agents' unit: the long side of the photo is 1.0 (#1093).
    LongEdge,
    Percent,
    /// Pixels of a returned image: `left`, `top` of its box in full-size pixels, and its `scale` (image pixels per full-size pixel).
    Image { left: f64, top: f64, scale: f64 },
    Cropped(CropView),
}

impl Space {
    pub const NAMES: &'static str = "pixels, long-edge, percent, image, cropped";
}

fn turned(frame: Frame, quarters: i32) -> Frame {
    if quarters.rem_euclid(2) == 1 { Frame { w: frame.h, h: frame.w } } else { frame }
}

/// A point in `from` to full-size pixels.
pub fn point_to_pixels(from: Space, frame: Frame, p: [f64; 2]) -> Result<[f64; 2], String> {
    Ok(match from {
        Space::Pixels => p,
        Space::LongEdge => [p[0] * frame.long(), p[1] * frame.long()],
        Space::Percent => [p[0] / 100.0 * frame.w, p[1] / 100.0 * frame.h],
        Space::Image { left, top, scale } => {
            if !(scale.is_finite() && scale > 0.0) {
                return Err("scale must be above 0 (the scale the tool reported: image pixels per full-size pixel)".into());
            }
            [left + p[0] / scale, top + p[1] / scale]
        }
        Space::Cropped(c) => {
            check_view(c)?;
            let t = turned(frame, c.quarters);
            let (a, b) = ((c.left + p[0] * (1.0 - c.left - c.right)) * t.w, (c.top + p[1] * (1.0 - c.top - c.bottom)) * t.h);
            // undo the user's clockwise turns: a point of the turned frame back in the upright one
            match c.quarters.rem_euclid(4) {
                1 => [b, frame.h - a],
                2 => [frame.w - a, frame.h - b],
                3 => [frame.w - b, a],
                _ => [a, b],
            }
        }
    })
}

/// A point in full-size pixels to `to`.
pub fn point_from_pixels(to: Space, frame: Frame, p: [f64; 2]) -> Result<[f64; 2], String> {
    Ok(match to {
        Space::Pixels => p,
        Space::LongEdge => [p[0] / frame.long(), p[1] / frame.long()],
        Space::Percent => [p[0] / frame.w * 100.0, p[1] / frame.h * 100.0],
        Space::Image { left, top, scale } => {
            if !(scale.is_finite() && scale > 0.0) {
                return Err("scale must be above 0 (the scale the tool reported: image pixels per full-size pixel)".into());
            }
            [(p[0] - left) * scale, (p[1] - top) * scale]
        }
        Space::Cropped(c) => {
            check_view(c)?;
            let t = turned(frame, c.quarters);
            let (a, b) = match c.quarters.rem_euclid(4) {
                1 => (frame.h - p[1], p[0]),
                2 => (frame.w - p[0], frame.h - p[1]),
                3 => (p[1], frame.w - p[0]),
                _ => (p[0], p[1]),
            };
            [(a / t.w - c.left) / (1.0 - c.left - c.right), (b / t.h - c.top) / (1.0 - c.top - c.bottom)]
        }
    })
}

/// A size (a width and a height, or the two radii of an ellipse) in `from` to full-size pixels.
pub fn size_to_pixels(from: Space, frame: Frame, s: [f64; 2]) -> Result<[f64; 2], String> {
    Ok(match from {
        Space::Pixels => s,
        Space::LongEdge => [s[0] * frame.long(), s[1] * frame.long()],
        Space::Percent => [s[0] / 100.0 * frame.w, s[1] / 100.0 * frame.h],
        Space::Image { scale, .. } => {
            if !(scale.is_finite() && scale > 0.0) {
                return Err("scale must be above 0 (the scale the tool reported: image pixels per full-size pixel)".into());
            }
            [s[0] / scale, s[1] / scale]
        }
        Space::Cropped(c) => {
            check_view(c)?;
            let t = turned(frame, c.quarters);
            let (da, db) = (s[0] * (1.0 - c.left - c.right) * t.w, s[1] * (1.0 - c.top - c.bottom) * t.h);
            if c.quarters.rem_euclid(2) == 1 { [db, da] } else { [da, db] }
        }
    })
}

/// A size in full-size pixels to `to`.
pub fn size_from_pixels(to: Space, frame: Frame, s: [f64; 2]) -> Result<[f64; 2], String> {
    Ok(match to {
        Space::Pixels => s,
        Space::LongEdge => [s[0] / frame.long(), s[1] / frame.long()],
        Space::Percent => [s[0] / frame.w * 100.0, s[1] / frame.h * 100.0],
        Space::Image { scale, .. } => {
            if !(scale.is_finite() && scale > 0.0) {
                return Err("scale must be above 0 (the scale the tool reported: image pixels per full-size pixel)".into());
            }
            [s[0] * scale, s[1] * scale]
        }
        Space::Cropped(c) => {
            check_view(c)?;
            let t = turned(frame, c.quarters);
            let (da, db) = if c.quarters.rem_euclid(2) == 1 { (s[1], s[0]) } else { (s[0], s[1]) };
            [da / t.w / (1.0 - c.left - c.right), db / t.h / (1.0 - c.top - c.bottom)]
        }
    })
}

fn check_view(c: CropView) -> Result<(), String> {
    if !(c.left + c.right < 0.999 && c.top + c.bottom < 0.999 && c.left >= 0.0 && c.right >= 0.0 && c.top >= 0.0 && c.bottom >= 0.0) {
        return Err("the crop leaves nothing of the photo (left + right and top + bottom must each be under 1)".into());
    }
    Ok(())
}

// ---- masks: pixels at the interface, the stored form inside ---------------------------------------------------------------

/// Which stored fields of a component are places (x, y) pairs, and which are sizes. A radial's `cx`, `cy` are percent of the width and the
/// height; its `rx`, `ry` are BOTH percent of the HEIGHT (so equal radii are a circle); a linear's points are percent of the width and the height.
const POINTS: [(&str, &str); 3] = [("cx", "cy"), ("x0", "y0"), ("x1", "y1")];

/// A component as the interface speaks it (full-size pixels) to the stored form (percent). Only a radial and a linear gradient have places.
pub fn component_to_stored(c: &mut Value, frame: Frame) {
    let Some(o) = c.as_object_mut() else { return };
    let kind = o.get("kind").and_then(Value::as_str).unwrap_or("").to_string();
    let num = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_f64);
    if kind == "radial" {
        for (xk, yk) in [("cx", "cy")] {
            if let (Some(x), Some(y)) = (num(o, xk), num(o, yk)) {
                o.insert(xk.into(), json!(x / frame.w * 100.0));
                o.insert(yk.into(), json!(y / frame.h * 100.0));
            }
        }
        // both radii are stored as percent of the picture's HEIGHT: pixels over the height keep a pixel circle a circle
        for k in ["rx", "ry"] {
            if let Some(r) = num(o, k) {
                o.insert(k.into(), json!(r / frame.h * 100.0));
            }
        }
    } else if kind == "linear" {
        for (xk, yk) in [POINTS[1], POINTS[2]] {
            if let (Some(x), Some(y)) = (num(o, xk), num(o, yk)) {
                o.insert(xk.into(), json!(x / frame.w * 100.0));
                o.insert(yk.into(), json!(y / frame.h * 100.0));
            }
        }
    } else if kind == "polygon" {
        // #936: points [[x, y], ...] in pixels; polygon_feather a fraction (0..1) of the shorter side, stored as percent
        map_points(o, |x, y| [x / frame.w * 100.0, y / frame.h * 100.0]);
        if let Some(f) = num(o, "polygon_feather") {
            o.insert("polygon_feather".into(), json!(f * 100.0));
        }
    }
}

/// Every [x, y] of a component's `points` through `f`.
fn map_points(o: &mut Map<String, Value>, f: impl Fn(f64, f64) -> [f64; 2]) {
    if let Some(Value::Array(pts)) = o.get_mut("points") {
        for p in pts.iter_mut() {
            if let (Some(x), Some(y)) = (p.get(0).and_then(Value::as_f64), p.get(1).and_then(Value::as_f64)) {
                *p = json!(f(x, y));
            }
        }
    }
}

/// The reverse: a stored component to the interface's pixels.
pub fn component_from_stored(c: &mut Value, frame: Frame) {
    let Some(o) = c.as_object_mut() else { return };
    let kind = o.get("kind").and_then(Value::as_str).unwrap_or("").to_string();
    let num = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_f64);
    if kind == "radial" {
        if let (Some(x), Some(y)) = (num(o, "cx"), num(o, "cy")) {
            o.insert("cx".into(), json!(x / 100.0 * frame.w));
            o.insert("cy".into(), json!(y / 100.0 * frame.h));
        }
        for k in ["rx", "ry"] {
            if let Some(r) = num(o, k) {
                o.insert(k.into(), json!(r / 100.0 * frame.h));
            }
        }
    } else if kind == "linear" {
        for (xk, yk) in [POINTS[1], POINTS[2]] {
            if let (Some(x), Some(y)) = (num(o, xk), num(o, yk)) {
                o.insert(xk.into(), json!(x / 100.0 * frame.w));
                o.insert(yk.into(), json!(y / 100.0 * frame.h));
            }
        }
    } else if kind == "polygon" {
        map_points(o, |x, y| [x / 100.0 * frame.w, y / 100.0 * frame.h]);
        if let Some(f) = num(o, "polygon_feather") {
            o.insert("polygon_feather".into(), json!(f / 100.0));
        }
    }
}

/// A list of masks from the interface (pixels) to the stored form.
pub fn masks_to_stored(masks: &mut [Value], frame: Frame) {
    for m in masks {
        for c in m.get_mut("components").and_then(Value::as_array_mut).into_iter().flatten() {
            component_to_stored(c, frame);
        }
    }
}

/// A list of stored masks to the interface (pixels).
pub fn masks_from_stored(masks: &mut [Value], frame: Frame) {
    for m in masks {
        for c in m.get_mut("components").and_then(Value::as_array_mut).into_iter().flatten() {
            component_from_stored(c, frame);
        }
    }
}

// ---- agents: long-edge proportions in, long-edge proportions out (#1093, JW 417a; was per-edge, #935) -------------------------------------
// An agent gives x as a fraction of the photo's WIDTH and y as a fraction of its HEIGHT (0 to 1, from the top-left of the upright, uncropped
// photo); a size along x is a fraction of the width, along y of the height. So a circle has rx != ry on a photo that is not square, and the
// replies say so. The core keeps full-size pixels: these functions are the only place that crosses, in front of the pixel <-> stored ones.

fn unit_in_bounds(name: &str, v: f64, max: f64, frame: Frame) -> Result<f64, String> {
    if v.is_finite() && v >= 0.0 && v <= max + 1e-9 {
        Ok(v)
    } else {
        Err(format!("{name} is {v}: places and sizes are long-edge proportions (the photo's long side is 1.0); here it must be 0 to {max:.6}. The {}.", frame.note()))
    }
}

/// An agent's component (long-edge proportions) to full-size pixels, in place. Refused, naming the field and the bounds, when a number is out of
/// 0 to 1. A radial's angle (degrees) and a polygon's feather (a fraction of the shorter side) are not places and are left alone.
pub fn component_agent_to_pixels(c: &mut Value, frame: Frame) -> Result<(), String> {
    let Some(o) = c.as_object_mut() else { return Ok(()) };
    let kind = o.get("kind").and_then(Value::as_str).unwrap_or("").to_string();
    let num = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_f64);
    let (mx, my) = (frame.w / frame.long(), frame.h / frame.long());
    let axes: [(&str, f64); 8] = [("cx", mx), ("cy", my), ("rx", mx), ("ry", my), ("x0", mx), ("y0", my), ("x1", mx), ("y1", my)];
    match kind.as_str() {
        "radial" | "linear" => {
            for (k, max) in axes {
                if let Some(v) = num(o, k) {
                    o.insert(k.into(), json!(unit_in_bounds(k, v, max, frame)? * frame.long()));
                }
            }
        }
        "polygon" => {
            if let Some(Value::Array(pts)) = o.get_mut("points") {
                for p in pts.iter_mut() {
                    if let (Some(x), Some(y)) = (p.get(0).and_then(Value::as_f64), p.get(1).and_then(Value::as_f64)) {
                        *p = json!([unit_in_bounds("a point's x", x, mx, frame)? * frame.long(), unit_in_bounds("a point's y", y, my, frame)? * frame.long()]);
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// A component in full-size pixels to the agent's long-edge proportions, in place (9 decimals).
pub fn component_pixels_to_agent(c: &mut Value, frame: Frame) {
    let Some(o) = c.as_object_mut() else { return };
    let kind = o.get("kind").and_then(Value::as_str).unwrap_or("").to_string();
    let num = |o: &Map<String, Value>, k: &str| o.get(k).and_then(Value::as_f64);
    match kind.as_str() {
        "radial" | "linear" => {
            for k in ["cx", "cy", "rx", "ry", "x0", "y0", "x1", "y1"] {
                if let Some(v) = num(o, k) {
                    o.insert(k.into(), json!(round9(v / frame.long())));
                }
            }
        }
        "polygon" => map_points(o, |x, y| [round9(x / frame.long()), round9(y / frame.long())]),
        _ => {}
    }
}

/// A list of masks from the agent's proportions to the stored form (through full-size pixels).
pub fn masks_agent_to_stored(masks: &mut [Value], frame: Frame) -> Result<(), String> {
    for m in masks.iter_mut() {
        for c in m.get_mut("components").and_then(Value::as_array_mut).into_iter().flatten() {
            component_agent_to_pixels(c, frame)?;
        }
    }
    masks_to_stored(masks, frame);
    Ok(())
}

/// A list of stored masks to the agent's proportions.
pub fn masks_stored_to_agent(masks: &mut [Value], frame: Frame) {
    masks_from_stored(masks, frame);
    for m in masks.iter_mut() {
        for c in m.get_mut("components").and_then(Value::as_array_mut).into_iter().flatten() {
            component_pixels_to_agent(c, frame);
        }
    }
}

// ---- removals: stored as fractions of the width and height; a size (r, size) is already a fraction of the LONG edge ----------------------

/// A spot list (`removals`, or the `spots` of develop_remove_run) from the agent's long-edge places to the stored form: a circle's `cx`, `cy` and a
/// brush point's `[x, y]` become fractions of the photo's width and height. `r` and `size` are fractions of the long edge already: the agent's unit.
pub fn spots_agent_to_stored(spots: &mut [Value], frame: Frame) -> Result<(), String> {
    let (mx, my) = (frame.w / frame.long(), frame.h / frame.long());
    for sp in spots.iter_mut() {
        let Some(o) = sp.as_object_mut() else { continue };
        if let (Some(x), Some(y)) = (o.get("cx").and_then(Value::as_f64), o.get("cy").and_then(Value::as_f64)) {
            o.insert("cx".into(), json!(unit_in_bounds("cx", x, mx, frame)? / mx));
            o.insert("cy".into(), json!(unit_in_bounds("cy", y, my, frame)? / my));
        }
        if let Some(Value::Array(pts)) = o.get_mut("points") {
            for p in pts.iter_mut() {
                if let (Some(x), Some(y)) = (p.get(0).and_then(Value::as_f64), p.get(1).and_then(Value::as_f64)) {
                    *p = json!([unit_in_bounds("a point's x", x, mx, frame)? / mx, unit_in_bounds("a point's y", y, my, frame)? / my]);
                }
            }
        }
    }
    Ok(())
}

/// The reverse: stored fractions of the width and height to the agent's long-edge places (9 decimals).
pub fn spots_stored_to_agent(spots: &mut [Value], frame: Frame) {
    let (mx, my) = (frame.w / frame.long(), frame.h / frame.long());
    for sp in spots.iter_mut() {
        let Some(o) = sp.as_object_mut() else { continue };
        if let (Some(x), Some(y)) = (o.get("cx").and_then(Value::as_f64), o.get("cy").and_then(Value::as_f64)) {
            o.insert("cx".into(), json!(round9(x * mx)));
            o.insert("cy".into(), json!(round9(y * my)));
        }
        if let Some(Value::Array(pts)) = o.get_mut("points") {
            for p in pts.iter_mut() {
                if let (Some(x), Some(y)) = (p.get(0).and_then(Value::as_f64), p.get(1).and_then(Value::as_f64)) {
                    *p = json!([round9(x * mx), round9(y * my)]);
                }
            }
        }
    }
}

// ---- the tool -------------------------------------------------------------------------------------------------------------

/// Parse a space from the tool's arguments: `name` (one of [`Space::NAMES`]) with, for `image`, `box` ({left, top} or [left, top]) and `scale`,
/// and for `cropped`, `crop` ({left, top, right, bottom} insets, 0..1) and `quarters`.
pub fn space_from(name: &str, args: &Value, view: Option<CropView>) -> Result<Space, String> {
    let n = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64);
    match name {
        "pixels" => Ok(Space::Pixels),
        "long-edge" | "long_edge" => Ok(Space::LongEdge),
        "percent" => Ok(Space::Percent),
        "fractions" | "per-edge" | "per_edge" => Err(format!("places are long-edge proportions now (the photo's long side is 1.0, the short side its fraction; a circle is rx = ry): use \"long-edge\" instead of \"{name}\". Systems: {}.", Space::NAMES)),
        "image" => {
            let b = args.get("box").ok_or("image needs box (the left/top of the returned image in full-size pixels) and scale, as the tool that returned it reported them")?;
            let (left, top) = match b {
                Value::Array(a) if a.len() >= 2 => (a[0].as_f64(), a[1].as_f64()),
                _ => (n(b, "left").or_else(|| n(b, "x")), n(b, "top").or_else(|| n(b, "y"))),
            };
            let scale = args.get("scale").and_then(Value::as_f64).unwrap_or(1.0);
            match (left, top) {
                (Some(left), Some(top)) => Ok(Space::Image { left, top, scale }),
                _ => Err("box is {left, top} (or [left, top]) in full-size pixels".into()),
            }
        }
        "cropped" => {
            if let Some(v) = view {
                return Ok(Space::Cropped(v));
            }
            let c = args.get("crop").ok_or("cropped needs the photo (filename, to read its crop) or crop {left, top, right, bottom} (insets, 0 to 1) and quarters")?;
            Ok(Space::Cropped(CropView {
                left: n(c, "left").unwrap_or(0.0),
                top: n(c, "top").unwrap_or(0.0),
                right: n(c, "right").unwrap_or(0.0),
                bottom: n(c, "bottom").unwrap_or(0.0),
                quarters: args.get("quarters").and_then(Value::as_i64).unwrap_or(0) as i32,
            }))
        }
        other => Err(format!("'{other}' is not a unit system; they are {}.", Space::NAMES)),
    }
}

/// `units_convert`: `from` and `to` (a system each), and `points` ([[x, y], ...]), `sizes` ([[w, h], ...]: widths and heights, or the two
/// radii of an ellipse), and/or `rects` ([[x, y, w, h], ...]). Returns the same lists in the `to` system. `view` is the photo's crop and
/// turns when the caller named a photo (and so `cropped` needs no `crop`).
pub fn convert(args: &Value, frame: Frame, view: Option<CropView>) -> Result<Value, String> {
    let name = |k: &str| args.get(k).and_then(Value::as_str).ok_or_else(|| format!("{k} is required: one of {}.", Space::NAMES));
    let from = space_from(name("from")?, args, view)?;
    let to = space_from(name("to")?, args, view)?;
    let list = |k: &str, n: usize| -> Result<Vec<Vec<f64>>, String> {
        match args.get(k) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(a)) => a
                .iter()
                .map(|row| {
                    let r: Option<Vec<f64>> = row.as_array().map(|r| r.iter().filter_map(Value::as_f64).collect());
                    match r {
                        Some(r) if r.len() == n && row.as_array().map(Vec::len) == Some(n) => Ok(r),
                        _ => Err(format!("{k} is a list of [{}] numbers", ["x", "y", "w", "h"][..n].join(", "))),
                    }
                })
                .collect(),
            Some(_) => Err(format!("{k} is a list of arrays of numbers")),
        }
    };
    let (points, sizes, rects) = (list("points", 2)?, list("sizes", 2)?, list("rects", 4)?);
    if points.is_empty() && sizes.is_empty() && rects.is_empty() {
        return Err("give points ([[x, y]]), sizes ([[w, h]]) and/or rects ([[x, y, w, h]]) to convert".into());
    }
    let round = round9;
    let mut out = Map::new();
    if !points.is_empty() {
        let v: Result<Vec<Value>, String> = points
            .iter()
            .map(|p| {
                let px = point_to_pixels(from, frame, [p[0], p[1]])?;
                let q = point_from_pixels(to, frame, px)?;
                Ok(json!([round(q[0]), round(q[1])]))
            })
            .collect();
        out.insert("points".into(), Value::Array(v?));
    }
    if !sizes.is_empty() {
        let v: Result<Vec<Value>, String> = sizes
            .iter()
            .map(|s| {
                let px = size_to_pixels(from, frame, [s[0], s[1]])?;
                let q = size_from_pixels(to, frame, px)?;
                Ok(json!([round(q[0]), round(q[1])]))
            })
            .collect();
        out.insert("sizes".into(), Value::Array(v?));
    }
    if !rects.is_empty() {
        let v: Result<Vec<Value>, String> = rects
            .iter()
            .map(|r| {
                // the rect's two corners, so a turn or a crop moves it right; the result is the box that holds them
                let a = point_to_pixels(from, frame, [r[0], r[1]])?;
                let b = point_to_pixels(from, frame, [r[0] + r[2], r[1] + r[3]])?;
                let (qa, qb) = (point_from_pixels(to, frame, a)?, point_from_pixels(to, frame, b)?);
                let (x0, x1) = (qa[0].min(qb[0]), qa[0].max(qb[0]));
                let (y0, y1) = (qa[1].min(qb[1]), qa[1].max(qb[1]));
                Ok(json!([round(x0), round(y0), round(x1 - x0), round(y1 - y0)]))
            })
            .collect();
        out.insert("rects".into(), Value::Array(v?));
    }
    out.insert("from".into(), json!(name("from")?));
    out.insert("to".into(), json!(name("to")?));
    out.insert("photo_size".into(), json!([frame.w, frame.h]));
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: Frame = Frame { w: 6000.0, h: 4000.0 };

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
    }

    #[test]
    fn long_edge_and_percent_map_to_pixels_and_back() {
        // F is 6000 x 4000: the long side (6000) is 1.0, so the short side is 0.666667
        assert!(close(point_to_pixels(Space::LongEdge, F, [0.5, 0.25]).unwrap(), [3000.0, 1500.0]));
        assert!(close(point_to_pixels(Space::Percent, F, [50.0, 25.0]).unwrap(), [3000.0, 1000.0]), "percent stays per-edge (Lightroom's convention)");
        assert!(close(point_from_pixels(Space::LongEdge, F, [3000.0, 1500.0]).unwrap(), [0.5, 0.25]));
        assert!(close(size_to_pixels(Space::LongEdge, F, [0.1, 0.1]).unwrap(), [600.0, 600.0]), "a long-edge circle is round in pixels");
        // a portrait: the long side is the height
        let p = Frame { w: 4000.0, h: 6000.0 };
        assert!(close(point_to_pixels(Space::LongEdge, p, [0.5, 0.5]).unwrap(), [3000.0, 3000.0]));
        assert!((p.w / p.long() - 0.666667).abs() < 1e-6 && p.note().contains("portrait") && F.note().contains("landscape"));
        assert!(F.note().contains("1.000000 x 0.666667"), "{}", F.note());
    }

    #[test]
    fn a_returned_image_maps_by_its_box_and_scale() {
        let img = Space::Image { left: 1631.0, top: 1679.0, scale: 0.5 };
        assert!(close(point_to_pixels(img, F, [100.0, 40.0]).unwrap(), [1831.0, 1759.0]), "a half-size image: its pixels are two full-size ones");
        assert!(close(point_from_pixels(img, F, [1831.0, 1759.0]).unwrap(), [100.0, 40.0]));
        assert!(close(size_to_pixels(img, F, [10.0, 10.0]).unwrap(), [20.0, 20.0]));
        assert!(point_to_pixels(Space::Image { left: 0.0, top: 0.0, scale: 0.0 }, F, [1.0, 1.0]).is_err());
    }

    #[test]
    fn a_polygons_points_and_feather_go_to_the_stored_form_and_back() {
        let mut c = json!({"kind": "polygon", "points": [[600.0, 400.0], [3000.0, 2000.0]], "polygon_feather": 0.05});
        component_to_stored(&mut c, F);
        assert_eq!(c["points"], json!([[10.0, 10.0], [50.0, 50.0]]));
        assert!((c["polygon_feather"].as_f64().unwrap() - 5.0).abs() < 1e-9);
        component_from_stored(&mut c, F);
        assert_eq!(c["points"], json!([[600.0, 400.0], [3000.0, 2000.0]]));
        assert!((c["polygon_feather"].as_f64().unwrap() - 0.05).abs() < 1e-9);
        // a radial's angle is degrees both ways and is not touched
        let mut r = json!({"kind": "radial", "cx": 3000.0, "cy": 2000.0, "rx": 400.0, "ry": 400.0, "angle": 30.0});
        component_to_stored(&mut r, F);
        assert_eq!(r["angle"], json!(30.0));
    }

    #[test]
    fn a_pixel_covers_i_to_i_plus_one_and_every_system_round_trips_at_fifty_thousand_pixels() {
        let f = Frame { w: 50_000.0, h: 33_333.0 };
        assert_eq!((pixel_of(10.0), pixel_of(10.999999), pixel_of(11.0)), (10, 10, 11));
        assert_eq!(pixel_centre(10), 10.5);
        for i in (0..50_000).step_by(1) {
            let x = pixel_centre(i);
            let frac = point_from_pixels(Space::LongEdge, f, [x, 1.5]).unwrap();
            let back = point_to_pixels(Space::LongEdge, f, [round9(frac[0]), round9(frac[1])]).unwrap();
            assert_eq!(pixel_of(back[0] + 1e-4), i, "pixel {i} comes back as {} through fractions", back[0]);
            let pct = point_from_pixels(Space::Percent, f, [x, 1.5]).unwrap();
            let back = point_to_pixels(Space::Percent, f, [round9(pct[0]), round9(pct[1])]).unwrap();
            assert_eq!(pixel_of(back[0] + 1e-4), i, "pixel {i} through percent");
        }
        // the whole conversion tool prints enough decimals: one pixel of 50,000 is 0.00002
        let r = convert(&json!({"from": "pixels", "to": "long-edge", "points": [[24999.5, 100.0]]}), f, None).unwrap();
        assert_eq!(r["points"][0][0], json!(0.49999));
        // the exact-pixels crop: whole edges round-trip through the insets
        for left in [0.0, 1.0, 12_345.0, 49_998.0] {
            let ins = crop_box_to_insets(f, [left, 10.0, left + 2.0, 20.0], true).unwrap();
            assert_eq!((crop_size(f, ins).0, crop_size(f, ins).1), (2, 10), "left {left}");
            assert_eq!((ins[0] * f.w).round(), left);
        }
        assert!(crop_box_to_insets(f, [0.4, 0.0, 10.0, 10.0], true).unwrap_err().contains("not a whole pixel"));
        assert_eq!(crop_box_to_insets(f, [0.4, 0.0, 10.4, 10.0], false).unwrap()[0], 0.0, "rounded half up to the nearest pixel");
        assert_eq!(round_size(2.5), 3);
        assert_eq!(round_size(0.2), 1, "never below one pixel");
        assert!(crop_box_to_insets(f, [5.0, 5.0, 5.2, 9.0], false).unwrap_err().contains("no whole pixel"));
    }

    #[test]
    fn the_cropped_view_undoes_the_crop_and_the_turns() {
        let crop = Space::Cropped(CropView { left: 0.25, top: 0.0, right: 0.25, bottom: 0.0, quarters: 0 });
        assert!(close(point_to_pixels(crop, F, [0.5, 0.5]).unwrap(), [3000.0, 2000.0]), "the middle of the view is the middle of the frame");
        assert!(close(point_to_pixels(crop, F, [0.0, 0.0]).unwrap(), [1500.0, 0.0]));
        assert!(close(size_to_pixels(crop, F, [1.0, 1.0]).unwrap(), [3000.0, 4000.0]), "the whole view is the cropped half");
        // one clockwise turn: the upright top-left corner is at the turned view's top-right
        let turned = Space::Cropped(CropView { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0, quarters: 1 });
        assert!(close(point_from_pixels(turned, F, [0.0, 0.0]).unwrap(), [1.0, 0.0]));
        assert!(close(point_to_pixels(turned, F, [1.0, 0.0]).unwrap(), [0.0, 0.0]));
        assert!(close(point_to_pixels(turned, F, [0.0, 0.0]).unwrap(), [0.0, 4000.0]), "and its top-left is the upright bottom-left");
        assert!(close(size_to_pixels(turned, F, [1.0, 0.5]).unwrap(), [3000.0, 4000.0]));
        for q in 0..4 {
            let s = Space::Cropped(CropView { left: 0.1, top: 0.2, right: 0.05, bottom: 0.3, quarters: q });
            let p = [1234.5, 987.25];
            let back = point_to_pixels(s, F, point_from_pixels(s, F, p).unwrap()).unwrap();
            assert!(close(back, p), "quarters {q}: {back:?}");
            let z = [321.0, 123.0];
            assert!(close(size_to_pixels(s, F, size_from_pixels(s, F, z).unwrap()).unwrap(), z), "sizes round-trip at {q} turns");
        }
        assert!(point_to_pixels(Space::Cropped(CropView { left: 0.6, top: 0.0, right: 0.6, bottom: 0.0, quarters: 0 }), F, [0.5, 0.5]).is_err());
    }

    #[test]
    fn a_pixel_circle_stays_a_circle_in_the_stored_form() {
        let mut m = vec![json!({ "components": [{ "kind": "radial", "cx": 3000.0, "cy": 1000.0, "rx": 200.0, "ry": 200.0 }, { "kind": "luminance", "lo": 5.0 }] })];
        masks_to_stored(&mut m, F);
        let c = &m[0]["components"][0];
        assert_eq!((c["cx"].as_f64(), c["cy"].as_f64(), c["rx"].as_f64(), c["ry"].as_f64()), (Some(50.0), Some(25.0), Some(5.0), Some(5.0)), "percent across and down; both radii percent of the height");
        assert_eq!(m[0]["components"][1]["lo"], 5.0, "a brightness range has no place and is left alone");
        masks_from_stored(&mut m, F);
        assert_eq!(m[0]["components"][0]["rx"], m[0]["components"][0]["ry"], "equal in pixels both ways");
        assert!((m[0]["components"][0]["cx"].as_f64().unwrap() - 3000.0).abs() < 1e-9);
    }

    #[test]
    fn agents_speak_long_edge_proportions_and_the_core_stays_in_pixels() {
        // the long side (6000 px) is 1.0 for both axes, and for sizes: a circle is rx = ry
        let mut c = json!({"kind": "radial", "cx": 0.5, "cy": 0.25, "rx": 0.1, "ry": 0.1, "angle": 30.0});
        component_agent_to_pixels(&mut c, F).unwrap();
        assert_eq!((c["cx"].as_f64(), c["cy"].as_f64(), c["rx"].as_f64(), c["ry"].as_f64()), (Some(3000.0), Some(1500.0), Some(600.0), Some(600.0)), "rx = ry is a circle on a 3:2 photo");
        assert_eq!(c["angle"], json!(30.0));
        component_pixels_to_agent(&mut c, F);
        assert!((c["rx"].as_f64().unwrap() - 0.1).abs() < 1e-12 && (c["cx"].as_f64().unwrap() - 0.5).abs() < 1e-12);
        let mut l = json!({"kind": "linear", "x0": 0.0, "y0": 0.5, "x1": 1.0, "y1": 0.5});
        component_agent_to_pixels(&mut l, F).unwrap();
        assert_eq!((l["x1"].as_f64(), l["y0"].as_f64()), (Some(6000.0), Some(3000.0)));
        // a polygon's points; its feather is already a fraction of the shorter side and is not touched
        let mut p = json!({"kind": "polygon", "points": [[0.1, 0.1], [0.5, 0.5], [0.9, 0.1]], "polygon_feather": 0.05});
        component_agent_to_pixels(&mut p, F).unwrap();
        assert_eq!(p["points"][1], json!([3000.0, 3000.0]));
        assert_eq!(p["polygon_feather"], json!(0.05));
        // out of bounds is refused with the bounds named
        let mut bad = json!({"kind": "radial", "cx": 1.5, "cy": 0.5, "rx": 0.1, "ry": 0.1});
        let e = component_agent_to_pixels(&mut bad, F).unwrap_err();
        assert!(e.contains("0 to 1.000000") && e.contains("cx") && e.contains("landscape"), "{e}");
        let mut bad = json!({"kind": "radial", "cx": 0.5, "cy": 0.8, "rx": 0.1, "ry": 0.1});
        assert!(component_agent_to_pixels(&mut bad, F).unwrap_err().contains("0 to 0.666667"), "the short side only goes to 0.666667");
        let mut bad = json!({"kind": "polygon", "points": [[0.5, -0.1], [0.2, 0.2], [0.3, 0.3]]});
        assert!(component_agent_to_pixels(&mut bad, F).unwrap_err().contains("0 to 0.666667"));
        // a whole mask list goes agent -> stored and back with the picture not moving
        let mut m = vec![json!({ "components": [{ "kind": "radial", "cx": 0.5, "cy": 0.25, "rx": 0.1, "ry": 0.1 }] })];
        masks_agent_to_stored(&mut m, F).unwrap();
        let c0 = &m[0]["components"][0];
        assert_eq!((c0["cx"].as_f64(), c0["cy"].as_f64(), c0["rx"].as_f64(), c0["ry"].as_f64()), (Some(50.0), Some(37.5), Some(15.0), Some(15.0)), "stored: percent across and down; both radii percent of the HEIGHT (0.1 of the 6000 px long side is 600 px, 15% of 4000): a circle");
        masks_stored_to_agent(&mut m, F);
        let c0 = &m[0]["components"][0];
        assert!((c0["rx"].as_f64().unwrap() - 0.1).abs() < 1e-9 && (c0["ry"].as_f64().unwrap() - 0.1).abs() < 1e-9 && (c0["cy"].as_f64().unwrap() - 0.25).abs() < 1e-9, "round trip: {c0}");
        // every pixel of a 50,000 px side survives pixel -> proportion (9 decimals) -> pixel, on a portrait and a landscape frame
        for fr in [Frame { w: 50_000.0, h: 33_333.0 }, Frame { w: 33_333.0, h: 50_000.0 }] {
            for i in (0..fr.w as i64).step_by(7) {
                let a = point_from_pixels(Space::LongEdge, fr, [pixel_centre(i), 1.5]).unwrap();
                let mut c = json!({"kind": "linear", "x0": round9(a[0]), "y0": round9(a[1]), "x1": 0.5, "y1": 0.5});
                component_agent_to_pixels(&mut c, fr).unwrap();
                assert_eq!(pixel_of(c["x0"].as_f64().unwrap() + 1e-4), i, "pixel {i} through the agent form");
            }
        }
    }

    #[test]
    fn the_tool_converts_points_sizes_and_rects_and_names_what_is_wrong() {
        let r = convert(&json!({ "from": "long-edge", "to": "pixels", "points": [[0.5, 0.5]], "sizes": [[0.01, 0.01]], "rects": [[0.1, 0.1, 0.2, 0.5]] }), F, None).unwrap();
        assert_eq!(r["points"][0], json!([3000.0, 3000.0]));
        assert_eq!(r["sizes"][0], json!([60.0, 60.0]));
        assert_eq!(r["rects"][0], json!([600.0, 600.0, 1200.0, 3000.0]));
        let r = convert(&json!({ "from": "image", "to": "pixels", "box": { "left": 1631, "top": 1679 }, "scale": 1, "points": [[10, 20]] }), F, None).unwrap();
        assert_eq!(r["points"][0], json!([1641.0, 1699.0]));
        assert!(convert(&json!({ "from": "inches", "to": "pixels", "points": [[1, 1]] }), F, None).unwrap_err().contains("'inches' is not a unit system"));
        assert!(convert(&json!({ "from": "pixels", "to": "percent" }), F, None).unwrap_err().contains("give points"));
        assert!(convert(&json!({ "from": "pixels", "to": "percent", "points": [[1]] }), F, None).unwrap_err().contains("points is a list of [x, y]"));
        assert!(convert(&json!({ "from": "image", "to": "pixels", "points": [[1, 1]] }), F, None).unwrap_err().contains("box"));
    }
}

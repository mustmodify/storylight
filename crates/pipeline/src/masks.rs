//! Masks (#147, #149; docs/design/masking.md, editing-requirements.md section 3): local adjustments
//! weighted by a per-pixel alpha. LightCraft's model: a mask has an invert flag, an Amount, ordered
//! components and a set of local sliders; each component is Add (max), Subtract (a * (1 - c)) or
//! Intersect (a * c), with its own invert; the local sliders are added to the global ones weighted by
//! the mask's alpha, in the one per-pixel stage (`graded_color` in pipeline_common.wgsl), so the
//! histogram and every export tile see the same masks the screen does.
//!
//! A range mask is math on the pixel, so it needs no texture: the masks travel to the shader as a
//! small uniform buffer of fixed blocks ([`pack`]). The first kind is the luminance range; colour
//! ranges, gradients and the AI masks add kinds (and, for the stored AI rasters, a texture).
//!
//! A component of kind [`Kind::Mask`] reads ANOTHER mask's alpha (#150, docs/design/mask-reference.md): the host orders the
//! packed blocks so a mask comes after the masks it reads ([`eval_order`]), and the shader keeps each mask's alpha as it
//! computes it, so a reference is one read: no recursion, no second evaluation.
//!
//! [`Mask::alpha`] is the same arithmetic as `mask_alpha` in the shader, on the CPU: the mirror the
//! GPU is held to by a test, and what `slcli` or a render without a window would use.

/// Masks a photo may carry (the shader's block array is this long).
pub const MAX_MASKS: usize = 16;
/// Components a mask may combine.
pub const MAX_COMPONENTS: usize = 16;
/// vec4s in one packed mask: head, three local rows, two per component, and a last row of the locals that are not per-pixel adds (Smooth, #907).
pub const BLOCK_VEC4S: usize = 5 + 2 * MAX_COMPONENTS;
/// The float where that last row starts in a block.
pub const BLOCK_TAIL: usize = 16 + 8 * MAX_COMPONENTS;
/// Floats in one packed mask.
pub const BLOCK_FLOATS: usize = BLOCK_VEC4S * 4;
/// The most points one polygon component may have (#936): a longer one is refused by name by the command registry.
pub const MAX_POLYGON_POINTS: usize = 256;
/// Points all of a photo's polygons may have together: the shader's pool, two points to a vec4 (#936).
pub const POLY_POOL_POINTS: usize = 2048;
/// Floats in the polygon pool, after the mask blocks.
pub const POOL_FLOATS: usize = POLY_POOL_POINTS * 2;
/// Where the Remove tool's guides start in the mask buffer (floats), after the polygon pool (#913, `spot_guides`).
pub const SPOT_GUIDES_AT: usize = MAX_MASKS * BLOCK_FLOATS + POOL_FLOATS;
/// Floats in the whole mask buffer: the blocks, the polygon points' pool, then the spot guides' region (all zero here: [`pack`] never draws a guide).
pub const BUFFER_FLOATS: usize = SPOT_GUIDES_AT + crate::spot_guides::FLOATS;

/// How a component joins what the mask has so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `max(a, c)`: the union.
    Add,
    /// `a * (1 - c)`.
    Subtract,
    /// `a * c`.
    Intersect,
}

/// What a component selects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// By the pixel's luminance, 0..1 as the screen would show it (sRGB-encoded, after the global
    /// Exposure): full between `lo` and `hi`, easing off over `lo_feather` below `lo` and
    /// `hi_feather` above `hi`.
    Luminance { lo: f32, lo_feather: f32, hi: f32, hi_feather: f32 },
    /// By colour: the pixels whose hue is within `width` degrees of `center` (full), easing off over
    /// `feather` more degrees, and colourful enough: saturation below `min_sat` (0..1) eases to nothing
    /// over its lower half, so greys and near-greys are left out. Hue and saturation are those of the
    /// pixel as the screen would show it (sRGB-encoded, after the global Exposure).
    Hue { center: f32, width: f32, feather: f32, min_sat: f32 },
    /// A linear gradient across the picture: full at (`x0`, `y0`), nothing at (`x1`, `y1`), eased
    /// between, holding beyond either end. Points are in the picture's own space (0..1 of the
    /// EXIF-oriented, uncropped image), so the gradient stays on its content through a crop, a straighten
    /// or the user's quarter-turns.
    Linear { x0: f32, y0: f32, x1: f32, y1: f32 },
    /// An ellipse: selected inside, easing off over the outer `feather` (0..1) of its radius. `cx`, `cy`
    /// are in the picture's own space; `rx`, `ry` are in units of the picture's HEIGHT, so equal radii
    /// are a circle.
    /// `angle` turns it clockwise, in degrees, about its centre (0 is the ellipse with `rx` across and `ry` down; #936).
    Radial { cx: f32, cy: f32, rx: f32, ry: f32, feather: f32, angle: f32 },
    /// A closed polygon (#936): selected inside, easing off over the inner `feather` (a fraction of the picture's shorter side) of its
    /// edge. Its points are `start`..`start + count` of the mask's `points` (the picture's own space, 0..1), in order, closed from the
    /// last to the first; fewer than 3 select nothing.
    Polygon { start: u32, count: u32, feather: f32 },
    /// A stored raster a model made (sky, plants, the subject...): the alpha of layer `layer` of the
    /// viewport's raster textures ([`MAX_RASTERS`] of them, each [`RASTER_SIZE`] square over the picture's
    /// own space, sampled bilinearly), so it stays on its content like a gradient does.
    Raster { layer: u32 },
    /// Another mask's final alpha (after its own invert and Amount; its local sliders are not read), `target` being its
    /// place in the photo's list of masks, or [`NO_MASK`] when the reference names nothing. A target that is not evaluated
    /// before this mask (a cycle, which the edit refuses and a stored file may still hold) reads as 0.
    Mask { target: u32 },
}

/// A reference that names no mask.
pub const NO_MASK: u32 = u32::MAX;

/// How many rasters a picture's masks can use at once (the layers of the raster textures).
pub const MAX_RASTERS: usize = 8;
/// A raster layer's side in texels: every raster is resampled to this square over the picture.
pub const RASTER_SIZE: u32 = 1024;
/// The hi tier (#861): a raster whose long side is over [`RASTER_SIZE`] (a precise-edges matte, stored 2048 on its long side) is kept at its
/// own size in a second texture array, [`HI_LAYERS`] deep, [`HI_RASTER_SIZE`] square, instead of being resampled to a 1024 square. The packed
/// layer of a hi raster is `HI_BASE + slot`; the raster's own width and height ride beside it in the component.
pub const HI_RASTER_SIZE: u32 = 2048;
/// How many hi rasters a picture can have at once. A further one is drawn from a 1024 layer, as every raster was before.
pub const HI_LAYERS: usize = 2;
/// The packed layer of hi slot 0: the 1024 layers are 0..MAX_RASTERS, the hi slots follow.
pub const HI_BASE: u32 = MAX_RASTERS as u32;
/// Where a layer's raster is, when it is in the hi tier: its slot and its own width and height.
pub type HiSlots = [Option<(u32, u32, u32)>; MAX_RASTERS];

/// A raster's value (0..1) at `pos` in the picture's own space, bilinear between texel centres, held at
/// the edges: what the shader reads from a raster layer, and how a raster is resampled onto one.
pub fn sample_raster(w: u32, h: u32, alpha: &[u8], pos: [f32; 2]) -> f32 {
    if w == 0 || h == 0 || alpha.len() < (w as usize) * (h as usize) {
        return 0.0;
    }
    let fx = (pos[0] * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (pos[1] * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let at = |x: u32, y: u32| alpha[(y * w + x) as usize] as f32 / 255.0;
    let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
    let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
    top * (1.0 - ty) + bottom * ty
}

/// What a range mask reads of a pixel: its luminance, hue and saturation as the screen would show
/// them (after the global Exposure). The shader computes the same in `apply_masks`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pixel {
    /// 0..1, sRGB-encoded luminance.
    pub luma: f32,
    /// Degrees, 0..360 (0 for a grey).
    pub hue: f32,
    /// 0..1, HSV saturation of the encoded colour.
    pub sat: f32,
    /// Where the pixel is in the picture's own space (0..1 of the oriented, uncropped image), for the
    /// gradients.
    pub pos: [f32; 2],
    /// The picture's width over its height, so a gradient works in a square space.
    pub aspect: f32,
    /// What each raster layer holds at this pixel, 0..1 (see [`sample_raster`]).
    pub raster: [f32; MAX_RASTERS],
}

impl Default for Pixel {
    fn default() -> Self {
        Pixel { luma: 0.0, hue: 0.0, sat: 0.0, pos: [0.5, 0.5], aspect: 1.5, raster: [0.0; MAX_RASTERS] }
    }
}

impl Pixel {
    /// This pixel at `pos` in a picture of `aspect`.
    pub fn at(self, pos: [f32; 2], aspect: f32) -> Pixel {
        Pixel { pos, aspect, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Component {
    pub op: Op,
    pub invert: bool,
    pub kind: Kind,
}

/// The sliders a mask carries, in the pipeline's units (the global ones': Exposure in EV, the rest
/// -1..1). They are added to the global sliders, weighted by the mask's alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Local {
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub temp: f32,
    pub tint: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub texture: f32,
    pub clarity: f32,
    /// Smooth (#907), 0..1: how much of the mask's broad, low-frequency luminance (creases, ridges) is flattened. Not a per-pixel add like the rest: the
    /// smooth.rs field is built from every mask's alpha times this.
    pub smooth: f32,
    /// Hue (#938), degrees -180..180: the selected pixels' hue turned by this much in OKLCH (lightness and chroma kept), times the mask's alpha, so a half-strength
    /// mask turns half the angle. 0 is no rotation and no cost.
    pub hue: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub invert: bool,
    /// 0..1: how strongly the mask applies.
    pub amount: f32,
    pub components: Vec<Component>,
    /// The points of the mask's polygon components (#936), one after another; a `Kind::Polygon` names its run.
    pub points: Vec<[f32; 2]>,
    pub local: Local,
}

/// The polygon's weight at `pos` (0..1 of the picture, `aspect` = width / height): inside the polygon (even-odd), full beyond `feather`
/// (a fraction of the shorter side) from the edge and easing to 0 at the edge; outside, 0. Distances are in a square space (x scaled by the
/// aspect), so the feather is the same width everywhere. The shader's `polygon_weight`, line for line.
pub fn polygon_weight(pts: &[[f32; 2]], pos: [f32; 2], aspect: f32, feather: f32) -> f32 {
    if pts.len() < 3 {
        return 0.0;
    }
    let p = [pos[0] * aspect, pos[1]];
    let mut inside = false;
    let mut best = f32::MAX;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let a = [pts[j][0] * aspect, pts[j][1]];
        let b = [pts[i][0] * aspect, pts[i][1]];
        if (b[1] > p[1]) != (a[1] > p[1]) && p[0] < (a[0] - b[0]) * (p[1] - b[1]) / (a[1] - b[1]) + b[0] {
            inside = !inside;
        }
        let ab = [b[0] - a[0], b[1] - a[1]];
        let ap = [p[0] - a[0], p[1] - a[1]];
        let len2 = ab[0] * ab[0] + ab[1] * ab[1];
        let t = if len2 > 1e-12 { ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let d = [ap[0] - ab[0] * t, ap[1] - ab[1] * t];
        best = best.min(d[0] * d[0] + d[1] * d[1]);
        j = i;
    }
    if !inside {
        return 0.0;
    }
    ease_up(0.0, feather.max(0.0) * aspect.min(1.0), best.sqrt())
}

/// `smoothstep` with the shader's convention for a zero-width edge: a step.
fn ease_up(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x >= e0 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `1 - smoothstep`, the zero-width edge a step that includes its own edge (`x <= e0` is inside).
fn ease_down(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x > e0 { 0.0 } else { 1.0 };
    }
    1.0 - ease_up(e0, e1, x)
}

impl Component {
    /// This component's weight at pixel `p`, before its invert. `other` is what a mask reference reads (the alpha of the mask
    /// at that place in the list, 0 when it is not available yet).
    fn weight(&self, p: Pixel, pts: &[[f32; 2]], other: &dyn Fn(u32) -> f32) -> f32 {
        match self.kind {
            Kind::Luminance { lo, lo_feather, hi, hi_feather } => ease_up(lo - lo_feather, lo, p.luma) * ease_down(hi, hi + hi_feather, p.luma),
            Kind::Hue { center, width, feather, min_sat } => {
                let d = (p.hue - center).abs() % 360.0;
                let d = d.min(360.0 - d);
                ease_down(width, width + feather, d) * ease_up(min_sat * 0.5, min_sat, p.sat)
            }
            Kind::Linear { x0, y0, x1, y1 } => {
                // in a square space: x scaled by the aspect, or the gradient's angle depends on the shape
                let ab = [(x1 - x0) * p.aspect, y1 - y0];
                let ap = [(p.pos[0] - x0) * p.aspect, p.pos[1] - y0];
                let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                if len2 < 1e-9 {
                    return 0.0;
                }
                let t = ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0);
                1.0 - t * t * (3.0 - 2.0 * t)
            }
            Kind::Radial { cx, cy, rx, ry, feather, angle } => {
                let v = [(p.pos[0] - cx) * p.aspect, p.pos[1] - cy];
                // turned back by the ellipse's own clockwise angle (y is down): an angle of 0 changes nothing
                let (s, c) = angle.to_radians().sin_cos();
                let u = [v[0] * c + v[1] * s, -v[0] * s + v[1] * c];
                let q = [u[0] / rx.max(1e-6), u[1] / ry.max(1e-6)];
                let d = (q[0] * q[0] + q[1] * q[1]).sqrt();
                ease_down(1.0 - feather, 1.0, d)
            }
            Kind::Polygon { start, count, feather } => {
                let s = (start as usize).min(pts.len());
                let e = (s + count as usize).min(pts.len());
                polygon_weight(&pts[s..e], p.pos, p.aspect, feather)
            }
            Kind::Raster { layer } => p.raster.get(layer as usize).copied().unwrap_or(0.0),
            Kind::Mask { target } => other(target),
        }
    }
}

impl Mask {
    /// The mask's alpha at pixel `p`: the components in order, then the mask's invert, then Amount.
    /// The shader's `mask_alpha`, line for line.
    pub fn alpha(&self, p: Pixel) -> f32 {
        self.alpha_with(p, &|_| 0.0)
    }

    /// [`Mask::alpha`] where a mask reference reads `other(target)`.
    pub fn alpha_with(&self, p: Pixel, other: &dyn Fn(u32) -> f32) -> f32 {
        let mut a = 0.0f32;
        for c in self.components.iter() {
            let w = c.weight(p, &self.points, other);
            let w = if c.invert { 1.0 - w } else { w };
            a = match c.op {
                Op::Add => a.max(w),
                Op::Subtract => a * (1.0 - w),
                Op::Intersect => a * w,
            };
        }
        if self.invert {
            a = 1.0 - a;
        }
        a * self.amount
    }
}

/// The order the masks are evaluated in (and packed in): every mask after the masks it reads, otherwise the photo's own order
/// (a depth-first walk). A reference back to a mask still being walked (a cycle) is left out of the walk, so it ends. Only the first
/// [`MAX_MASKS`] masks count. `result[k]` is the place in the list of the mask evaluated k-th.
pub fn eval_order(masks: &[Mask]) -> Vec<usize> {
    fn visit(i: usize, masks: &[Mask], n: usize, state: &mut [u8], out: &mut Vec<usize>) {
        state[i] = 1;
        for c in masks[i].components.iter() {
            if let Kind::Mask { target } = c.kind {
                let t = target as usize;
                if t < n && state[t] == 0 {
                    visit(t, masks, n, state, out);
                }
            }
        }
        state[i] = 2;
        out.push(i);
    }
    let n = masks.len().min(MAX_MASKS);
    let mut state = vec![0u8; n];
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if state[i] == 0 {
            visit(i, masks, n, &mut state, &mut out);
        }
    }
    out
}

/// `pos[i]` = where mask `i` of the list is in `order` (its block index when packed).
fn positions(order: &[usize]) -> Vec<usize> {
    let mut pos = vec![0usize; order.len()];
    for (k, &i) in order.iter().enumerate() {
        pos[i] = k;
    }
    pos
}

/// Every mask's alpha at pixel `p`, in the photo's own order, references resolved the way the shader does (a reference reads
/// the target's alpha only when the target is evaluated before it).
pub fn alphas(masks: &[Mask], p: Pixel) -> Vec<f32> {
    let order = eval_order(masks);
    let pos = positions(&order);
    let n = order.len();
    let mut a = vec![0.0f32; n];
    for &i in &order {
        let v = {
            let done = &a;
            masks[i].alpha_with(p, &|t| {
                let t = t as usize;
                if t < n && pos[t] < pos[i] { done[t] } else { 0.0 }
            })
        };
        a[i] = v;
    }
    a
}

/// Whether the selection of mask `i` reads the photo's colours (a brightness or colour rule, here or in a mask it reads). A raster, a
/// gradient and a reference to such a mask do not: they can be drawn from places alone ([`selection_thumb`]).
pub fn reads_pixels(masks: &[Mask], i: usize) -> bool {
    fn walk(masks: &[Mask], i: usize, seen: &mut Vec<usize>) -> bool {
        if i >= masks.len() || seen.contains(&i) {
            return false;
        }
        seen.push(i);
        masks[i].components.iter().any(|c| match c.kind {
            Kind::Luminance { .. } | Kind::Hue { .. } => true,
            Kind::Mask { target } => walk(masks, target as usize, seen),
            _ => false,
        })
    }
    walk(masks, i, &mut Vec::new())
}

/// The longest side of a mask's thumbnail, in pixels (the coverage pass reads back 96 px on the long edge too).
pub const THUMB_LONG: u32 = 96;

/// The thumbnail's size for a picture of `aspect` (width over height): [`THUMB_LONG`] on the long edge.
pub fn thumb_size(aspect: f32) -> (u32, u32) {
    let a = if aspect.is_finite() && aspect > 0.05 { aspect.min(20.0) } else { 1.0 };
    if a >= 1.0 {
        (THUMB_LONG, ((THUMB_LONG as f32 / a).round() as u32).max(1))
    } else {
        (((THUMB_LONG as f32 * a).round() as u32).max(1), THUMB_LONG)
    }
}

/// What mask `i` of `masks` selects, as a [`thumb_size`] grid of alpha bytes (white = selected), for a mask that does not read the photo's
/// colours ([`reads_pixels`]); `None` for one that does (the app reads those back from the GPU's coverage pass). It is the mask's selection,
/// components in order and then its invert, WITHOUT Amount: the card shows where, not how strongly. `rasters[layer]` is `(w, h, alpha)` of the
/// raster on that layer (a layer with none reads 0, like the shader). The CPU mirror, so it costs no GPU pass.
pub fn selection_thumb(masks: &[Mask], i: usize, rasters: &[Option<(u32, u32, &[u8])>], aspect: f32) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h) = thumb_size(aspect);
    selection_grid(masks, i, rasters, aspect, w, h).map(|a| (w, h, a))
}

/// [`selection_thumb`] on a `w` x `h` grid: what Flatten (#934) bakes a mask into (a stored raster is the selection at a size). `None` for a
/// mask that reads the photo's colours, which a grid of places cannot hold.
pub fn selection_grid(masks: &[Mask], i: usize, rasters: &[Option<(u32, u32, &[u8])>], aspect: f32, w: u32, h: u32) -> Option<Vec<u8>> {
    if i >= masks.len() || reads_pixels(masks, i) {
        return None;
    }
    let full: Vec<Mask> = masks.iter().cloned().map(|mut m| { m.amount = 1.0; m }).collect();
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let pos = [(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32];
            let mut p = Pixel::default().at(pos, aspect);
            for (l, r) in rasters.iter().enumerate().take(MAX_RASTERS) {
                if let Some((rw, rh, alpha)) = r {
                    p.raster[l] = sample_raster(*rw, *rh, alpha, pos);
                }
            }
            out.push((alphas(&full, p)[i].clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
    }
    Some(out)
}

/// The overlay's style bits (#855), packed above the block in the display's `masks.y` (256 x the bits): the heat map instead of red.
pub const OVERLAY_HEAT: u32 = 1;
/// The photo under the heat map greyer and darker, so the map's colours never compete with the subject's.
pub const OVERLAY_DESATURATE: u32 = 2;
/// The mask's alpha alone, as grey: what [`crate::Viewport::mask_coverage`] draws and reads.
pub const OVERLAY_ALPHA_ONLY: u32 = 4;

/// Matplotlib's inferno (OpenCV's COLORMAP_INFERNO, the map JW liked on the Texture pages) at steps 0, 8 .. 248 and 255 of 256, sRGB
/// levels: the same anchors the display shader holds, linear between them.
const INFERNO_ANCHORS: [[u8; 3]; 33] = [[0, 0, 4], [4, 3, 18], [11, 7, 36], [21, 11, 55], [33, 12, 74], [47, 10, 91], [61, 9, 101], [74, 12, 107], [87, 16, 110], [100, 21, 110], [113, 25, 110], [125, 30, 109], [138, 34, 106], [151, 39, 102], [163, 44, 97], [176, 49, 91], [188, 55, 84], [199, 62, 76], [210, 70, 68], [219, 80, 59], [228, 90, 49], [235, 102, 40], [241, 115, 29], [246, 128, 19], [249, 142, 9], [251, 157, 7], [252, 172, 17], [251, 188, 33], [249, 203, 53], [245, 219, 76], [242, 234, 105], [243, 246, 138], [252, 255, 164]];

/// The heat map's colour for a strength 0..1, as sRGB levels: the CPU mirror of the shader's `inferno` (a test holds it to the table).
pub fn inferno_at(t: f32) -> [f32; 3] {
    let x = t.clamp(0.0, 1.0) * 255.0;
    let (i, f) = if x >= 248.0 { (31usize, (x - 248.0) / 7.0) } else { let i = (x / 8.0).floor() as usize; (i, (x - i as f32 * 8.0) / 8.0) };
    let (a, b) = (INFERNO_ANCHORS[i], INFERNO_ANCHORS[i + 1]);
    [0, 1, 2].map(|c| a[c] as f32 + (b[c] as f32 - a[c] as f32) * f)
}

/// Everything outside a small selection fades toward black (#855 slice 2): the display reads the darkness from the fade field.
pub const OVERLAY_FADE: u32 = 8;
/// The fade field's size: a square of one byte a texel over the output frame.
pub const FADE_SIZE: u32 = 64;
/// A selection over half strength in under this share of the frame is small: the rest of the photo fades (JW 2026-11-01; provisional).
pub const SMALL_SELECTION: f32 = 0.05;
/// How dark the far side goes (80 %), and how far from the match it gets there (15 % of the frame's diagonal): JW's gradient.
pub const FADE_DARKEST: f32 = 0.8;
pub const FADE_REACH: f32 = 0.15;

/// The fade field of a mask's alpha: [`FADE_SIZE`] square bytes over the frame, each the darkness (0..=255 of [`FADE_DARKEST`]) for a
/// pixel by its distance from the selection: none right around it, a smooth fall to the darkest at [`FADE_REACH`] of the diagonal.
/// `alpha` is `w` x `h` bytes, the frame at any size (the coverage readback); the selection is what is at least half as strong as the
/// strongest alpha. No selection at all gives a field of zeros (nothing fades: there is nothing to look at).
pub fn fade_field(alpha: &[u8], w: u32, h: u32) -> Vec<u8> {
    let n = FADE_SIZE as usize;
    let (w, h) = (w as usize, h as usize);
    let max = alpha.iter().copied().max().unwrap_or(0);
    if w == 0 || h == 0 || alpha.len() < w * h || max < 3 {
        return vec![0; n * n];
    }
    let hit: Vec<bool> = alpha[..w * h].iter().map(|&a| a as f32 >= max as f32 * 0.5).collect();
    // two-pass chamfer distance, in pixels (1 across, 1.414 along a diagonal)
    let inf = 1e9f32;
    let mut d: Vec<f32> = hit.iter().map(|&b| if b { 0.0 } else { inf }).collect();
    let at = |x: usize, y: usize| y * w + x;
    for y in 0..h {
        for x in 0..w {
            let mut v = d[at(x, y)];
            if x > 0 { v = v.min(d[at(x - 1, y)] + 1.0); }
            if y > 0 { v = v.min(d[at(x, y - 1)] + 1.0); }
            if x > 0 && y > 0 { v = v.min(d[at(x - 1, y - 1)] + 1.414); }
            if x + 1 < w && y > 0 { v = v.min(d[at(x + 1, y - 1)] + 1.414); }
            d[at(x, y)] = v;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let mut v = d[at(x, y)];
            if x + 1 < w { v = v.min(d[at(x + 1, y)] + 1.0); }
            if y + 1 < h { v = v.min(d[at(x, y + 1)] + 1.0); }
            if x + 1 < w && y + 1 < h { v = v.min(d[at(x + 1, y + 1)] + 1.414); }
            if x > 0 && y + 1 < h { v = v.min(d[at(x - 1, y + 1)] + 1.414); }
            d[at(x, y)] = v;
        }
    }
    let reach = ((w * w + h * h) as f32).sqrt() * FADE_REACH;
    let mut out = vec![0u8; n * n];
    for ty in 0..n {
        for tx in 0..n {
            let sx = (((tx as f32 + 0.5) / n as f32) * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
            let sy = (((ty as f32 + 0.5) / n as f32) * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
            let (x0, y0) = (sx.floor() as usize, sy.floor() as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
            let top = d[at(x0, y0)] * (1.0 - fx) + d[at(x1, y0)] * fx;
            let bot = d[at(x0, y1)] * (1.0 - fx) + d[at(x1, y1)] * fx;
            let f = ((top * (1.0 - fy) + bot * fy) / reach).clamp(0.0, 1.0);
            let smooth = f * f * (3.0 - 2.0 * f);
            out[ty * n + tx] = (smooth * FADE_DARKEST * 255.0 + 0.5) as u8;
        }
    }
    out
}

/// The block (1-based, 0 = none) the mask the user shows (`which`, 1-based, 0 = none) is packed in.
pub fn overlay_block(masks: &[Mask], which: u32) -> u32 {
    let order = eval_order(masks);
    if which == 0 || which as usize > order.len() {
        return which;
    }
    positions(&order)[which as usize - 1] as u32 + 1
}

fn encode(x: f32) -> f32 {
    let v = if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
    v.clamp(0.0, 1.0)
}

/// Hue (degrees) and saturation of an RGB colour, as HSV.
pub fn hue_sat(c: [f32; 3]) -> (f32, f32) {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let d = mx - mn;
    let mut h = 0.0;
    if d > 1e-6 {
        h = if mx == c[0] {
            let h = (c[1] - c[2]) / d;
            if h < 0.0 { h + 6.0 } else { h }
        } else if mx == c[1] {
            2.0 + (c[2] - c[0]) / d
        } else {
            4.0 + (c[0] - c[1]) / d
        };
        h *= 60.0;
    }
    (h, if mx > 1e-6 { d / mx } else { 0.0 })
}

/// What a range mask reads of a linear working-image colour: the colour after the GLOBAL white balance
/// (the caller applies it; `graded_color` does) scaled by the global Exposure, clamped, sRGB-encoded,
/// and measured. A range follows the global sliders, so a hue picked off the screen lands where it was
/// picked; a mask's own local sliders never move what it selects.
pub fn pixel_of(linear: [f32; 3], exposure_ev: f32) -> Pixel {
    let g = exposure_ev.exp2();
    let e = [(linear[0] * g).clamp(0.0, 1.0), (linear[1] * g).clamp(0.0, 1.0), (linear[2] * g).clamp(0.0, 1.0)];
    let luma = encode(0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2]);
    let (hue, sat) = hue_sat([encode(e[0]), encode(e[1]), encode(e[2])]);
    Pixel { luma, hue, sat, ..Pixel::default() }
}

/// The luminance a range mask reads: the working-image luminance (linear, after the camera's white
/// balance), scaled by the global Exposure and sRGB-encoded, clamped to 0..1. The shader computes the
/// same in `apply_masks`.
pub fn range_value(linear_luma: f32, exposure_ev: f32) -> f32 {
    let x = (linear_luma * exposure_ev.exp2()).clamp(0.0, 1.0);
    let v = if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
    v.clamp(0.0, 1.0)
}

/// A linear sRGB colour as OKLab (the shader's `oklab_from_linear`, line for line).
pub fn oklab_from_linear(c: [f32; 3]) -> [f32; 3] {
    let l = (0.4122214708 * c[0] + 0.5363325363 * c[1] + 0.0514459929 * c[2]).max(0.0).powf(1.0 / 3.0);
    let m = (0.2119034982 * c[0] + 0.6806995451 * c[1] + 0.1073969566 * c[2]).max(0.0).powf(1.0 / 3.0);
    let s = (0.0883024619 * c[0] + 0.2817188376 * c[1] + 0.6299787005 * c[2]).max(0.0).powf(1.0 / 3.0);
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

/// OKLab as linear sRGB, not clamped (the shader's `linear_from_oklab`).
pub fn linear_from_oklab(lab: [f32; 3]) -> [f32; 3] {
    let l = lab[0] + 0.3963377774 * lab[1] + 0.2158037573 * lab[2];
    let m = lab[0] - 0.1055613458 * lab[1] - 0.0638541728 * lab[2];
    let s = lab[0] - 0.0894841775 * lab[1] - 1.2914855480 * lab[2];
    let (l3, m3, s3) = (l * l * l, m * m * m, s * s * s);
    [
        4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
        -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
        -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3,
    ]
}

/// A linear colour with its OKLCH hue turned by `degrees`, lightness and chroma kept; unclamped (the shader clamps at 0). The shader's `hue_rotate`.
/// 0 degrees returns the colour untouched, bit for bit.
pub fn rotate_hue(c: [f32; 3], degrees: f32) -> [f32; 3] {
    if degrees == 0.0 {
        return c;
    }
    let lab = oklab_from_linear(c);
    let (s, k) = degrees.to_radians().sin_cos();
    linear_from_oklab([lab[0], lab[1] * k - lab[2] * s, lab[1] * s + lab[2] * k])
}

/// The shader's uniform: [`MAX_MASKS`] blocks of [`BLOCK_VEC4S`] vec4s, the masks beyond
/// [`MAX_MASKS`] (and the components beyond [`MAX_COMPONENTS`]) left out.
///
/// A block: head `(amount, invert, components, read)` (`read` 1 when a later mask reads this one's alpha); local rows `(exposure, contrast, highlights,
/// shadows)`, `(whites, blacks, temp, tint)`, `(saturation, vibrance, texture, clarity)`; then per
/// component `(op, invert, kind, extra)` and four numbers: kind 0 luminance `(lo, lo_feather, hi,
/// hi_feather)`; 1 hue `(centre, width, feather, min_sat)`; 2 linear `(x0, y0, x1, y1)`; 3 radial
/// `(cx, cy, rx, ry)` with its feather in `extra`; 4 raster, its layer in `extra`; 5 another mask, its block in `extra`
/// (255: none); the tail vec4 is `(smooth, hue, 0, 0)`. The blocks are in [`eval_order`], so a reference's block is always an earlier one.
pub fn pack(masks: &[Mask]) -> Vec<f32> {
    pack_tiered(masks, &[None; MAX_RASTERS])
}

/// [`pack`] with the hi tier (#861): a raster component whose layer is in `hi` packs `HI_BASE + slot` and the raster's own size
/// (`(w, h)` in the component's last two numbers); every other component packs exactly as [`pack`] always did.
pub fn pack_tiered(masks: &[Mask], hi: &HiSlots) -> Vec<f32> {
    let mut out = vec![0.0f32; BUFFER_FLOATS];
    let order = eval_order(masks);
    let pos = positions(&order);
    // which blocks a LATER block reads: only those keep their alpha in the shader's array (a render with no references stores nothing)
    let mut read = vec![false; order.len()];
    for (blk, &mi) in order.iter().enumerate() {
        for c in masks[mi].components.iter() {
            if let Kind::Mask { target } = c.kind {
                let t = target as usize;
                if t < pos.len() && pos[t] < blk {
                    read[pos[t]] = true;
                }
            }
        }
    }
    let mut next_point = 0usize; // the polygon pool's fill, in points
    for (blk, &mi) in order.iter().enumerate() {
        let m = &masks[mi];
        let (blocks, pool) = out.split_at_mut(MAX_MASKS * BLOCK_FLOATS);
        let b = &mut blocks[blk * BLOCK_FLOATS..(blk + 1) * BLOCK_FLOATS];
        debug_assert!(m.components.len() <= MAX_COMPONENTS, "the command registry refuses a mask past {MAX_COMPONENTS} components (#934); pack never drops one");
        let comps = &m.components[..m.components.len().min(MAX_COMPONENTS)];
        let l = &m.local;
        b[0..4].copy_from_slice(&[m.amount, m.invert as u8 as f32, comps.len() as f32, read[blk] as u8 as f32]);
        b[4..8].copy_from_slice(&[l.exposure, l.contrast, l.highlights, l.shadows]);
        b[8..12].copy_from_slice(&[l.whites, l.blacks, l.temp, l.tint]);
        b[12..16].copy_from_slice(&[l.saturation, l.vibrance, l.texture, l.clarity]);
        b[BLOCK_TAIL] = l.smooth;
        b[BLOCK_TAIL + 1] = l.hue;
        for (k, c) in comps.iter().enumerate() {
            let at = 16 + k * 8;
            let op = match c.op {
                Op::Add => 0.0,
                Op::Subtract => 1.0,
                Op::Intersect => 2.0,
            };
            match c.kind {
                Kind::Luminance { lo, lo_feather, hi, hi_feather } => {
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 0.0, 0.0]);
                    b[at + 4..at + 8].copy_from_slice(&[lo, lo_feather, hi, hi_feather]);
                }
                Kind::Hue { center, width, feather, min_sat } => {
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 1.0, 0.0]);
                    b[at + 4..at + 8].copy_from_slice(&[center, width, feather, min_sat]);
                }
                Kind::Linear { x0, y0, x1, y1 } => {
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 2.0, 0.0]);
                    b[at + 4..at + 8].copy_from_slice(&[x0, y0, x1, y1]);
                }
                Kind::Radial { cx, cy, rx, ry, feather, angle } => {
                    // the angle rides in the kind's fraction (3 + angle / 360 * 0.49), so an angle of 0 packs exactly as it always did
                    let kind = 3.0 + angle.rem_euclid(360.0) / 360.0 * 0.49;
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, kind, feather]);
                    b[at + 4..at + 8].copy_from_slice(&[cx, cy, rx, ry]);
                }
                Kind::Polygon { start, count, feather } => {
                    // the points go to the pool (two to a vec4); a run that does not fit selects nothing
                    let s = (start as usize).min(m.points.len());
                    let run = &m.points[s..(s + count as usize).min(m.points.len())];
                    let n = if run.len() <= MAX_POLYGON_POINTS && next_point + run.len() <= POLY_POOL_POINTS { run.len() } else { 0 };
                    for (k, p) in run[..n].iter().enumerate() {
                        let at_pt = (next_point + k) * 2;
                        pool[at_pt..at_pt + 2].copy_from_slice(p);
                    }
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 6.0, feather]);
                    b[at + 4..at + 8].copy_from_slice(&[next_point as f32, n as f32, 0.0, 0.0]);
                    next_point += n;
                }
                Kind::Raster { layer } => match hi.get(layer as usize).copied().flatten() {
                    Some((slot, w, h)) => {
                        debug_assert!((slot as usize) < HI_LAYERS, "a hi slot is under {HI_LAYERS}: {slot}");
                        b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 4.0, (HI_BASE + slot) as f32]);
                        b[at + 6..at + 8].copy_from_slice(&[w as f32, h as f32]);
                    }
                    None => {
                        // a layer on no raster is u32::MAX (it selects nothing); a real one is under MAX_RASTERS, so it can never read as a hi slot
                        debug_assert!(layer == u32::MAX || (layer as usize) < MAX_RASTERS, "a raster layer is under {MAX_RASTERS} (hi slots are packed from {HI_BASE}): {layer}");
                        b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 4.0, layer as f32])
                    }
                },
                Kind::Mask { target } => {
                    // the target's block when it is packed before this one; 255 (reads nothing) otherwise
                    let t = target as usize;
                    let slot = if t < pos.len() && pos[t] < blk { pos[t] as f32 } else { 255.0 };
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 5.0, slot]);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    /// OpenCV's COLORMAP_INFERNO, all 256 entries (sRGB levels): what Dev-2's 'where Auto went' panels drew and JW liked (#855).
    const INFERNO_256: [[u8; 3]; 256] = [
        [0, 0, 4], [1, 0, 5], [1, 1, 6], [1, 1, 8], [2, 1, 10], [2, 2, 12],
        [2, 2, 14], [3, 2, 16], [4, 3, 18], [4, 3, 20], [5, 4, 23], [6, 4, 25],
        [7, 5, 27], [8, 5, 29], [9, 6, 31], [10, 7, 34], [11, 7, 36], [12, 8, 38],
        [13, 8, 41], [14, 9, 43], [16, 9, 45], [17, 10, 48], [18, 10, 50], [20, 11, 52],
        [21, 11, 55], [22, 11, 57], [24, 12, 60], [25, 12, 62], [27, 12, 65], [28, 12, 67],
        [30, 12, 69], [31, 12, 72], [33, 12, 74], [35, 12, 76], [36, 12, 79], [38, 12, 81],
        [40, 11, 83], [41, 11, 85], [43, 11, 87], [45, 11, 89], [47, 10, 91], [49, 10, 92],
        [50, 10, 94], [52, 10, 95], [54, 9, 97], [56, 9, 98], [57, 9, 99], [59, 9, 100],
        [61, 9, 101], [62, 9, 102], [64, 10, 103], [66, 10, 104], [68, 10, 104], [69, 10, 105],
        [71, 11, 106], [73, 11, 106], [74, 12, 107], [76, 12, 107], [77, 13, 108], [79, 13, 108],
        [81, 14, 108], [82, 14, 109], [84, 15, 109], [85, 15, 109], [87, 16, 110], [89, 16, 110],
        [90, 17, 110], [92, 18, 110], [93, 18, 110], [95, 19, 110], [97, 19, 110], [98, 20, 110],
        [100, 21, 110], [101, 21, 110], [103, 22, 110], [105, 22, 110], [106, 23, 110], [108, 24, 110],
        [109, 24, 110], [111, 25, 110], [113, 25, 110], [114, 26, 110], [116, 26, 110], [117, 27, 110],
        [119, 28, 109], [120, 28, 109], [122, 29, 109], [124, 29, 109], [125, 30, 109], [127, 30, 108],
        [128, 31, 108], [130, 32, 108], [132, 32, 107], [133, 33, 107], [135, 33, 107], [136, 34, 106],
        [138, 34, 106], [140, 35, 105], [141, 35, 105], [143, 36, 105], [144, 37, 104], [146, 37, 104],
        [147, 38, 103], [149, 38, 103], [151, 39, 102], [152, 39, 102], [154, 40, 101], [155, 41, 100],
        [157, 41, 100], [159, 42, 99], [160, 42, 99], [162, 43, 98], [163, 44, 97], [165, 44, 96],
        [166, 45, 96], [168, 46, 95], [169, 46, 94], [171, 47, 94], [173, 48, 93], [174, 48, 92],
        [176, 49, 91], [177, 50, 90], [179, 50, 90], [180, 51, 89], [182, 52, 88], [183, 53, 87],
        [185, 53, 86], [186, 54, 85], [188, 55, 84], [189, 56, 83], [191, 57, 82], [192, 58, 81],
        [193, 58, 80], [195, 59, 79], [196, 60, 78], [198, 61, 77], [199, 62, 76], [200, 63, 75],
        [202, 64, 74], [203, 65, 73], [204, 66, 72], [206, 67, 71], [207, 68, 70], [208, 69, 69],
        [210, 70, 68], [211, 71, 67], [212, 72, 66], [213, 74, 65], [215, 75, 63], [216, 76, 62],
        [217, 77, 61], [218, 78, 60], [219, 80, 59], [221, 81, 58], [222, 82, 56], [223, 83, 55],
        [224, 85, 54], [225, 86, 53], [226, 87, 52], [227, 89, 51], [228, 90, 49], [229, 92, 48],
        [230, 93, 47], [231, 94, 46], [232, 96, 45], [233, 97, 43], [234, 99, 42], [235, 100, 41],
        [235, 102, 40], [236, 103, 38], [237, 105, 37], [238, 106, 36], [239, 108, 35], [239, 110, 33],
        [240, 111, 32], [241, 113, 31], [241, 115, 29], [242, 116, 28], [243, 118, 27], [243, 120, 25],
        [244, 121, 24], [245, 123, 23], [245, 125, 21], [246, 126, 20], [246, 128, 19], [247, 130, 18],
        [247, 132, 16], [248, 133, 15], [248, 135, 14], [248, 137, 12], [249, 139, 11], [249, 140, 10],
        [249, 142, 9], [250, 144, 8], [250, 146, 7], [250, 148, 7], [251, 150, 6], [251, 151, 6],
        [251, 153, 6], [251, 155, 6], [251, 157, 7], [252, 159, 7], [252, 161, 8], [252, 163, 9],
        [252, 165, 10], [252, 166, 12], [252, 168, 13], [252, 170, 15], [252, 172, 17], [252, 174, 18],
        [252, 176, 20], [252, 178, 22], [252, 180, 24], [251, 182, 26], [251, 184, 29], [251, 186, 31],
        [251, 188, 33], [251, 190, 35], [250, 192, 38], [250, 194, 40], [250, 196, 42], [250, 198, 45],
        [249, 199, 47], [249, 201, 50], [249, 203, 53], [248, 205, 55], [248, 207, 58], [247, 209, 61],
        [247, 211, 64], [246, 213, 67], [246, 215, 70], [245, 217, 73], [245, 219, 76], [244, 221, 79],
        [244, 223, 83], [244, 225, 86], [243, 227, 90], [243, 229, 93], [242, 230, 97], [242, 232, 101],
        [242, 234, 105], [241, 236, 109], [241, 237, 113], [241, 239, 117], [241, 241, 121], [242, 242, 125],
        [242, 244, 130], [243, 245, 134], [243, 246, 138], [244, 248, 142], [245, 249, 146], [246, 250, 150],
        [248, 251, 154], [249, 252, 157], [250, 253, 161], [252, 255, 164],
    ];

    /// #855: the shader's 33-anchor heat map (`inferno_at` is its CPU mirror) stays within 3 levels per channel of the 256-entry table
    /// at every one of its 256 steps.
    #[test]
    fn the_fade_is_clear_at_the_match_and_falls_smoothly_to_eighty_percent() {
        // a 96 x 64 frame with a 4 x 4 match near the left edge
        let (w, h) = (96u32, 64u32);
        let mut alpha = vec![0u8; (w * h) as usize];
        for y in 30..34 {
            for x in 8..12 {
                alpha[(y * w + x) as usize] = 255;
            }
        }
        let f = super::fade_field(&alpha, w, h);
        let n = super::FADE_SIZE as usize;
        let at = |fx: f32, fy: f32| f[((fy * n as f32) as usize).min(n - 1) * n + ((fx * n as f32) as usize).min(n - 1)] as f32 / 255.0;
        assert!(at(10.0 / 96.0, 32.0 / 64.0) < 0.02, "clear on the match: {}", at(10.0 / 96.0, 0.5));
        assert!(at(14.0 / 96.0, 32.0 / 64.0) < 0.1, "and right around it: {}", at(14.0 / 96.0, 0.5));
        let far = at(0.95, 0.5);
        assert!((far - super::FADE_DARKEST).abs() < 0.02, "80 % dark far away: {far}");
        let mut last = -1.0f32;
        for i in 0..24 {
            let v = at((10 + i * 3) as f32 / 96.0, 0.5);
            assert!(v >= last - 0.01, "it only gets darker with distance ({last} then {v} at {i})");
            last = v;
        }
        assert!(super::fade_field(&vec![0u8; (w * h) as usize], w, h).iter().all(|&v| v == 0), "no match, nothing fades");
    }

    #[test]
    fn the_heat_map_stays_within_three_levels_of_the_inferno_table() {
        let mut worst = 0.0f32;
        for (i, want) in INFERNO_256.iter().enumerate() {
            let got = super::inferno_at(i as f32 / 255.0);
            for c in 0..3 {
                worst = worst.max((got[c] - want[c] as f32).abs());
            }
        }
        assert!(worst <= 3.0, "the heat map is {worst} levels off the table");
        assert_eq!(super::inferno_at(0.0).map(|v| v as u8), [0, 0, 4], "0 % is the table's black-purple");
        assert_eq!(super::inferno_at(1.0).map(|v| v as u8), [252, 255, 164], "100 % is its pale yellow");
    }
    use super::*;

    /// A grey pixel of range value `v` (no hue).
    fn grey(v: f32) -> Pixel {
        Pixel { luma: v, hue: 0.0, sat: 0.0, ..Pixel::default() }
    }

    fn lum(lo: f32, lof: f32, hi: f32, hif: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Luminance { lo, lo_feather: lof, hi, hi_feather: hif } }
    }

    fn mask(components: Vec<Component>) -> Mask {
        Mask { invert: false, amount: 1.0, components, points: Vec::new(), local: Local::default() }
    }

    #[test]
    fn a_luminance_range_selects_its_band_and_eases_off_over_its_feathers() {
        let m = mask(vec![lum(0.4, 0.1, 0.8, 0.1)]);
        assert_eq!(m.alpha(grey(0.5)), 1.0, "inside");
        assert_eq!(m.alpha(grey(0.2)), 0.0, "below the feather");
        assert_eq!(m.alpha(grey(0.95)), 0.0, "above the feather");
        let up = m.alpha(grey(0.35));
        assert!(up > 0.0 && up < 1.0, "on the lower ramp: {up}");
        assert!((m.alpha(grey(0.35)) - 0.5).abs() < 1e-6, "halfway up the smoothstep is a half");
        assert!((m.alpha(grey(0.85)) - 0.5).abs() < 1e-6, "and halfway down");
        let hard = mask(vec![lum(0.4, 0.0, 0.8, 0.0)]);
        assert_eq!((hard.alpha(grey(0.39)), hard.alpha(grey(0.4)), hard.alpha(grey(0.8)), hard.alpha(grey(0.81))), (0.0, 1.0, 1.0, 0.0), "no feather is a step, edges inside");
    }

    #[test]
    fn invert_amount_and_the_three_ops_combine_as_lightcrafts_do() {
        let mut m = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        m.invert = true;
        assert_eq!((m.alpha(grey(0.2)), m.alpha(grey(0.7))), (1.0, 0.0), "the mask inverted");
        m.invert = false;
        m.amount = 0.4;
        assert!((m.alpha(grey(0.7)) - 0.4).abs() < 1e-6, "Amount scales it");
        m.amount = 1.0;
        m.components[0].invert = true;
        assert_eq!((m.alpha(grey(0.2)), m.alpha(grey(0.7))), (1.0, 0.0), "a component inverted");
        let add = mask(vec![lum(0.0, 0.0, 0.2, 0.0), lum(0.8, 0.0, 1.0, 0.0)]);
        assert_eq!((add.alpha(grey(0.1)), add.alpha(grey(0.5)), add.alpha(grey(0.9))), (1.0, 0.0, 1.0), "Add is the union");
        let mut sub = mask(vec![lum(0.0, 0.0, 1.0, 0.0), lum(0.4, 0.0, 0.6, 0.0)]);
        sub.components[1].op = Op::Subtract;
        assert_eq!((sub.alpha(grey(0.1)), sub.alpha(grey(0.5))), (1.0, 0.0), "Subtract takes the band out");
        let mut inter = mask(vec![lum(0.0, 0.0, 0.6, 0.0), lum(0.4, 0.0, 1.0, 0.0)]);
        inter.components[1].op = Op::Intersect;
        assert_eq!((inter.alpha(grey(0.1)), inter.alpha(grey(0.5)), inter.alpha(grey(0.9))), (0.0, 1.0, 0.0), "Intersect keeps the overlap");
        assert_eq!(mask(vec![]).alpha(grey(0.5)), 0.0, "a mask with no components selects nothing");
    }

    #[test]
    fn the_range_value_is_the_exposed_luminance_as_the_screen_encodes_it() {
        assert_eq!(range_value(0.0, 0.0), 0.0);
        assert!((range_value(1.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((range_value(0.18, 0.0) - 0.4614).abs() < 1e-3, "middle grey encodes to about 0.46");
        assert!((range_value(0.09, 1.0) - range_value(0.18, 0.0)).abs() < 1e-6, "global Exposure moves the pixel along the range");
        assert!((range_value(5.0, 0.0) - 1.0).abs() < 1e-6 && range_value(5.0, 0.0) <= 1.0, "clamped");
    }

    fn hue(center: f32, width: f32, feather: f32, min_sat: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Hue { center, width, feather, min_sat } }
    }

    fn px(r: f32, g: f32, b: f32) -> Pixel {
        pixel_of([r, g, b], 0.0)
    }

    #[test]
    fn a_hue_range_selects_colours_near_its_hue_and_leaves_greys_out() {
        // sky blue: hue 210, within 40 degrees (full), 20 more to ease off, ignoring weak colour
        let m = mask(vec![hue(210.0, 40.0, 20.0, 0.2)]);
        let sky = px(0.1, 0.3, 0.8);
        assert!((sky.hue - 220.0).abs() < 8.0, "a blue pixel reads about 220 degrees: {}", sky.hue);
        assert_eq!(m.alpha(sky), 1.0, "sky is selected");
        assert_eq!(m.alpha(px(0.8, 0.3, 0.1)), 0.0, "an orange pixel is not");
        assert_eq!(m.alpha(px(0.2, 0.2, 0.2)), 0.0, "a grey is not, whatever its hue reads");
        let edge = m.alpha(Pixel { luma: 0.5, hue: 260.0, sat: 0.8, ..Pixel::default() });
        assert!(edge > 0.0 && edge < 1.0, "on the soft edge: {edge}");
        assert_eq!(m.alpha(Pixel { luma: 0.5, hue: 280.0, sat: 0.8, ..Pixel::default() }), 0.0, "past the soft edge");
        // the circle wraps: red at 350 degrees is near 10
        let red = mask(vec![hue(5.0, 20.0, 0.0, 0.0)]);
        assert_eq!((red.alpha(Pixel { luma: 0.5, hue: 355.0, sat: 0.9, ..Pixel::default() }), red.alpha(Pixel { luma: 0.5, hue: 20.0, sat: 0.9, ..Pixel::default() })), (1.0, 1.0), "across 0/360");
        assert_eq!(red.alpha(Pixel { luma: 0.5, hue: 100.0, sat: 0.9, ..Pixel::default() }), 0.0);
        // a brightness range and a hue range intersect: bright sky only
        let mut both = mask(vec![hue(210.0, 40.0, 20.0, 0.2), lum(0.6, 0.0, 1.0, 0.0)]);
        both.components[1].op = Op::Intersect;
        assert_eq!(both.alpha(Pixel { luma: 0.8, hue: 215.0, sat: 0.7, ..Pixel::default() }), 1.0);
        assert_eq!(both.alpha(Pixel { luma: 0.3, hue: 215.0, sat: 0.7, ..Pixel::default() }), 0.0, "dark sky is out");
    }

    fn lin(x0: f32, y0: f32, x1: f32, y1: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Linear { x0, y0, x1, y1 } }
    }

    fn rad(cx: f32, cy: f32, rx: f32, ry: f32, feather: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Radial { cx, cy, rx, ry, feather, angle: 0.0 } }
    }

    fn at(x: f32, y: f32, aspect: f32) -> Pixel {
        Pixel::default().at([x, y], aspect)
    }


    fn rot(cx: f32, cy: f32, rx: f32, ry: f32, angle: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Radial { cx, cy, rx, ry, feather: 0.0, angle } }
    }

    /// A mask of one polygon (#936): its points in the mask's pool.
    fn poly_mask(points: &[[f32; 2]], feather: f32) -> Mask {
        let mut m = mask(vec![Component { op: Op::Add, invert: false, kind: Kind::Polygon { start: 0, count: points.len() as u32, feather } }]);
        m.points = points.to_vec();
        m
    }

    #[test]
    fn a_radial_with_an_angle_of_zero_is_todays_radial_exactly() {
        let (plain, zero) = (mask(vec![rad(0.5, 0.4, 0.3, 0.2, 0.4)]), mask(vec![rot(0.5, 0.4, 0.3, 0.2, 0.0)]));
        let zero = Mask { components: vec![Component { kind: Kind::Radial { cx: 0.5, cy: 0.4, rx: 0.3, ry: 0.2, feather: 0.4, angle: 0.0 }, ..zero.components[0] }], ..zero };
        for i in 0..=20 {
            for j in 0..=20 {
                let p = at(i as f32 / 20.0, j as f32 / 20.0, 1.5);
                assert_eq!(plain.alpha(p), zero.alpha(p), "at {i},{j}");
            }
        }
        // and it packs exactly as before: kind 3, nothing in the fraction
        assert_eq!(pack(&[zero])[16 + 2], 3.0);
    }

    #[test]
    fn a_radial_turns_clockwise_about_its_centre() {
        // a long flat ellipse (rx 0.4, ry 0.05, in heights) at the middle of a square picture, turned 90 degrees: it is now tall
        let flat = mask(vec![rot(0.5, 0.5, 0.4, 0.05, 0.0)]);
        let turned = mask(vec![rot(0.5, 0.5, 0.4, 0.05, 90.0)]);
        assert_eq!(flat.alpha(at(0.8, 0.5, 1.0)), 1.0);
        assert_eq!(flat.alpha(at(0.5, 0.8, 1.0)), 0.0);
        assert_eq!(turned.alpha(at(0.8, 0.5, 1.0)), 0.0, "no longer across");
        assert_eq!(turned.alpha(at(0.5, 0.8, 1.0)), 1.0, "now down");
        // 45 degrees clockwise (y is down): the long axis runs from the top-left to the bottom-right
        let diag = mask(vec![rot(0.5, 0.5, 0.4, 0.05, 45.0)]);
        assert_eq!(diag.alpha(at(0.7, 0.7, 1.0)), 1.0, "bottom-right of the middle is on the axis");
        assert_eq!(diag.alpha(at(0.7, 0.3, 1.0)), 0.0, "top-right is off it");
        // a turn of 360 is none
        assert_eq!(mask(vec![rot(0.5, 0.5, 0.4, 0.05, 360.0)]).alpha(at(0.8, 0.5, 1.0)), 1.0);
    }

    #[test]
    fn a_four_point_polygon_selects_the_same_places_as_that_rectangle() {
        let rect = [[0.2, 0.3], [0.7, 0.3], [0.7, 0.8], [0.2, 0.8]];
        let m = poly_mask(&rect, 0.0);
        for i in 0..=40 {
            for j in 0..=40 {
                let (x, y) = (i as f32 / 40.0, j as f32 / 40.0);
                let inside = x > 0.2 && x < 0.7 && y > 0.3 && y < 0.8;
                let edge = [0.2, 0.7].iter().any(|e| (x - e).abs() < 1e-6) || [0.3, 0.8].iter().any(|e| (y - e).abs() < 1e-6);
                if !edge {
                    assert_eq!(m.alpha(at(x, y, 1.5)) == 1.0, inside, "at {x},{y}");
                }
            }
        }
        // the same on another shaped picture, and wound the other way
        let rev = [rect[3], rect[2], rect[1], rect[0]];
        assert_eq!(poly_mask(&rev, 0.0).alpha(at(0.4, 0.5, 0.7)), 1.0);
        assert_eq!(m.alpha(at(0.9, 0.5, 0.7)), 0.0);
    }

    #[test]
    fn a_polygons_feather_rises_monotonically_from_the_edge_inward_and_is_full_beyond_it() {
        let rect = [[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]];
        let m = poly_mask(&rect, 0.2);
        // across the left edge on the middle row of a square picture: outside 0, then rising to full at 0.2 in
        let row: Vec<f32> = (0..=60).map(|i| m.alpha(at(0.05 + i as f32 * 0.005, 0.5, 1.0))).collect();
        assert_eq!(row[0], 0.0, "outside");
        for w in row.windows(2) {
            assert!(w[1] >= w[0] - 1e-6, "monotone: {} then {}", w[0], w[1]);
        }
        assert!(row.iter().any(|&a| a > 0.1 && a < 0.9), "it eases");
        assert_eq!(m.alpha(at(0.5, 0.5, 1.0)), 1.0, "full beyond the feather");
        assert_eq!(m.alpha(at(0.5, 0.5, 1.0)), 1.0);
        // its width is the same in a wide picture: a fraction of the SHORTER side (the height here)
        let wide = poly_mask(&[[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]], 0.2);
        assert!((wide.alpha(at(0.5, 0.1 + 0.2 * 0.5, 2.0)) - 0.5).abs() < 0.02, "half way through the feather in height");
        // fewer than three points select nothing
        assert_eq!(poly_mask(&[[0.1, 0.1], [0.9, 0.9]], 0.0).alpha(at(0.5, 0.5, 1.0)), 0.0);
    }

    #[test]
    fn polygons_pack_into_the_pool_one_after_another_and_a_run_that_does_not_fit_selects_nothing() {
        let a = poly_mask(&[[0.1, 0.1], [0.9, 0.1], [0.5, 0.9]], 0.0);
        let b = poly_mask(&[[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]], 0.0);
        let buf = pack(&[a, b]);
        let pool = MAX_MASKS * BLOCK_FLOATS;
        assert_eq!(buf.len(), BUFFER_FLOATS);
        assert_eq!(&buf[16 + 2..16 + 4], &[6.0, 0.0], "block 0, component 0: kind 6, feather 0");
        assert_eq!(&buf[16 + 4..16 + 6], &[0.0, 3.0], "its run: from 0, 3 points");
        assert_eq!(&buf[BLOCK_FLOATS + 16 + 4..BLOCK_FLOATS + 16 + 6], &[3.0, 4.0], "the next mask's run starts after it");
        assert_eq!(&buf[pool..pool + 4], &[0.1, 0.1, 0.9, 0.1]);
        assert_eq!(&buf[pool + 6..pool + 8], &[0.2, 0.2], "the second mask's first point is the pool's fourth");
        let big: Vec<[f32; 2]> = (0..MAX_POLYGON_POINTS + 1).map(|i| [i as f32 / 300.0, 0.5]).collect();
        let m = poly_mask(&big, 0.0);
        assert_eq!(pack(&[m])[16 + 5], 0.0, "over the cap it packs as no points (the registry refuses it by name before)");
    }
    #[test]
    fn a_linear_gradient_is_full_at_its_start_nothing_at_its_end_and_holds_beyond() {
        let m = mask(vec![lin(0.25, 0.5, 0.75, 0.5)]);
        assert_eq!(m.alpha(at(0.25, 0.5, 1.5)), 1.0, "at the start");
        assert_eq!(m.alpha(at(0.0, 0.1, 1.5)), 1.0, "beyond the start it holds");
        assert!((m.alpha(at(0.5, 0.9, 1.5)) - 0.5).abs() < 1e-6, "halfway is a half, whatever the height");
        assert_eq!(m.alpha(at(0.75, 0.5, 1.5)), 0.0, "at the end");
        assert_eq!(m.alpha(at(1.0, 0.5, 1.5)), 0.0, "beyond the end");
        let vertical = mask(vec![lin(0.5, 0.0, 0.5, 1.0)]);
        assert!(vertical.alpha(at(0.1, 0.1, 1.5)) > 0.9 && vertical.alpha(at(0.9, 0.9, 1.5)) < 0.1, "top to bottom");
        assert_eq!(mask(vec![lin(0.5, 0.5, 0.5, 0.5)]).alpha(at(0.5, 0.5, 1.5)), 0.0, "a gradient of no length selects nothing");
    }

    #[test]
    fn a_gradient_works_in_a_square_space_so_its_angle_does_not_depend_on_the_picture_shape() {
        // corner to corner of a 2:1 picture: the gradient runs along the picture's diagonal in pixels
        let m = mask(vec![lin(0.0, 0.0, 1.0, 1.0)]);
        let wide = m.alpha(at(1.0, 0.0, 2.0));
        let square = m.alpha(at(1.0, 0.0, 1.0));
        assert!((square - 0.5).abs() < 1e-6, "in a square picture the other corner is level with the middle");
        assert!((wide - 0.104).abs() < 0.01, "in a 2:1 picture it is nearer the start's side: {wide}");
    }

    #[test]
    fn a_radial_gradient_is_an_ellipse_in_units_of_the_pictures_height() {
        let m = mask(vec![rad(0.5, 0.5, 0.2, 0.2, 0.5)]);
        assert_eq!(m.alpha(at(0.5, 0.5, 1.5)), 1.0, "the centre");
        // 0.2 of the height to the right is 0.2 / 1.5 of the width
        assert_eq!(m.alpha(at(0.5 + 0.2 / 1.5, 0.5, 1.5)), 0.0, "on the edge the feather has eased to nothing");
        assert_eq!(m.alpha(at(0.5, 0.5 + 0.09, 1.5)), 1.0, "inside the solid part (under half the radius)");
        let on_feather = m.alpha(at(0.5, 0.5 + 0.15, 1.5));
        assert!(on_feather > 0.0 && on_feather < 1.0, "on the feather: {on_feather}");
        assert_eq!(m.alpha(at(0.9, 0.9, 1.5)), 0.0, "outside");
        let hard = mask(vec![rad(0.5, 0.5, 0.2, 0.2, 0.0)]);
        assert_eq!((hard.alpha(at(0.5, 0.69, 1.5)), hard.alpha(at(0.5, 0.71, 1.5))), (1.0, 0.0), "no feather is a hard edge");
        let tall = mask(vec![rad(0.5, 0.5, 0.1, 0.4, 0.0)]);
        assert_eq!((tall.alpha(at(0.5, 0.85, 1.5)), tall.alpha(at(0.5 + 0.15 / 1.5, 0.5, 1.5))), (1.0, 0.0), "radii are separate");
        let mut inverted = mask(vec![rad(0.5, 0.5, 0.2, 0.2, 0.0)]);
        inverted.components[0].invert = true;
        assert_eq!((inverted.alpha(at(0.5, 0.5, 1.5)), inverted.alpha(at(0.9, 0.9, 1.5))), (0.0, 1.0), "inverted, everything but the ellipse");
    }

    #[test]
    fn the_pixel_a_mask_reads_is_the_exposed_encoded_colour() {
        let p = pixel_of([0.18, 0.18, 0.18], 0.0);
        assert!((p.luma - 0.4614).abs() < 1e-3 && p.sat == 0.0 && p.hue == 0.0, "a grey");
        let (h, s) = hue_sat([1.0, 0.0, 0.0]);
        assert_eq!((h, s), (0.0, 1.0), "red");
        assert_eq!(hue_sat([0.0, 1.0, 0.0]).0, 120.0);
        assert_eq!(hue_sat([0.0, 0.0, 1.0]).0, 240.0);
        let brighter = pixel_of([0.05, 0.05, 0.05], 2.0);
        assert!((brighter.luma - pixel_of([0.2, 0.2, 0.2], 0.0).luma).abs() < 1e-6, "Exposure moves the pixel up the range");
    }

    fn reference(target: u32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Mask { target } }
    }

    /// #150: a mask that reads another is that mask's alpha, through its own invert and op, whichever of the two comes first in the list.
    #[test]
    fn a_mask_reads_another_masks_final_alpha_in_whatever_order_they_are_listed() {
        let mut sky = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        sky.amount = 0.6;
        let user = mask(vec![reference(1)]);
        let (dark, bright) = (grey(0.2), grey(0.9));
        // the user's mask is listed FIRST and reads the second
        let a = alphas(&[user.clone(), sky.clone()], bright);
        assert_eq!(a, vec![0.6, 0.6], "it reads the target after its Amount");
        assert_eq!(alphas(&[user.clone(), sky.clone()], dark), vec![0.0, 0.0]);
        // listed after: the same
        let user_last = mask(vec![reference(0)]);
        assert_eq!(alphas(&[sky.clone(), user_last.clone()], bright), vec![0.6, 0.6]);
        // the component's own invert, then the mask's op: everything the sky is not, and a Subtract of it
        let mut inv = user_last.clone();
        inv.components[0].invert = true;
        assert!((alphas(&[sky.clone(), inv.clone()], bright)[1] - 0.4).abs() < 1e-6, "1 - 0.6");
        assert_eq!(alphas(&[sky.clone(), inv.clone()], dark)[1], 1.0);
        let mut cut = mask(vec![lum(0.0, 0.0, 1.0, 0.0), reference(0)]);
        cut.components[1].op = Op::Subtract;
        assert!((alphas(&[sky.clone(), cut], bright)[1] - 0.4).abs() < 1e-6, "everything, minus the sky");
        // a chain: C reads B reads A
        let chain = [mask(vec![reference(1)]), mask(vec![reference(2)]), sky.clone()];
        assert_eq!(alphas(&chain, bright), vec![0.6, 0.6, 0.6]);
        assert_eq!(eval_order(&chain), vec![2, 1, 0], "a mask comes after the masks it reads");
        // Mask::alpha on its own has nothing to read
        assert_eq!(user_last.alpha(bright), 0.0);
    }

    /// #150 (a): a reference reads the target as the overlay shows it, after the target's own invert and its Amount: a target at Amount
    /// 50 % with invert on, read through a reference, has exactly the alpha the target itself has (`Mask::alpha`, the shader's `mask_alpha`
    /// the overlay draws), and the referencing component's own invert is applied on top of that.
    #[test]
    fn a_reference_reads_the_target_as_its_overlay_shows_it() {
        let mut target = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        target.invert = true;
        target.amount = 0.5;
        let reader = mask(vec![reference(0)]);
        let mut flipped = mask(vec![reference(0)]);
        flipped.components[0].invert = true;
        for v in [0.1, 0.4, 0.5, 0.6, 0.9] {
            let p = grey(v);
            let shown = target.alpha(p);
            let got = alphas(&[target.clone(), reader.clone(), flipped.clone()], p);
            assert_eq!(got[0], shown, "the target is its own alpha");
            assert_eq!(got[1], shown, "through a reference at {v}: exactly what the overlay shows");
            assert!((got[2] - (1.0 - shown)).abs() < 1e-6, "the reader's own invert is applied on top, at {v}");
        }
        assert_eq!((target.alpha(grey(0.1)), target.alpha(grey(0.9))), (0.5, 0.0), "the shape the test reads: half where it is inverted in, none where it is out");
    }

    /// #150: a reference to nothing, to a mask past the end, to itself or round a cycle reads 0 and the walk ends.
    #[test]
    fn a_reference_that_names_nothing_or_closes_a_cycle_reads_nothing() {
        let sky = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        let b = grey(0.9);
        assert_eq!(alphas(&[mask(vec![reference(NO_MASK)]), sky.clone()], b)[0], 0.0, "no target");
        assert_eq!(alphas(&[mask(vec![reference(7)]), sky.clone()], b)[0], 0.0, "past the end");
        assert_eq!(alphas(&[mask(vec![reference(0)])], b), vec![0.0], "itself");
        // A reads B reads A, with a luminance band in each so a leak would show
        let a = mask(vec![lum(0.5, 0.0, 1.0, 0.0), reference(1)]);
        let c = mask(vec![lum(0.5, 0.0, 1.0, 0.0), reference(0)]);
        let order = eval_order(&[a.clone(), c.clone()]);
        assert_eq!(order.len(), 2, "both are evaluated once: {order:?}");
        let got = alphas(&[a.clone(), c.clone()], b);
        assert!(got.iter().all(|v| *v == 1.0), "each is its own band joined by Add (max) with what its back edge reads (0): {got:?}");
        // a longer cycle ends too
        let ring = [mask(vec![reference(1)]), mask(vec![reference(2)]), mask(vec![reference(0)])];
        assert_eq!(alphas(&ring, b), vec![0.0; 3]);
        assert_eq!(eval_order(&ring).len(), 3);
    }

    /// #150: packing puts the blocks in evaluation order and a reference names its target's block, 255 when it is not earlier.
    #[test]
    fn packing_orders_the_blocks_so_a_reference_names_an_earlier_one() {
        let sky = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        let user = mask(vec![reference(1)]);
        let packed = pack(&[user.clone(), sky.clone()]);
        // block 0 is the sky (the user's mask reads it, so it goes first), block 1 the user's mask
        assert_eq!(packed[2], 1.0, "block 0 has one component");
        assert_eq!(&packed[20..24], &[0.5, 0.0, 1.0, 0.0], "block 0 holds the sky's range");
        let b1 = BLOCK_FLOATS;
        assert_eq!(&packed[b1 + 16..b1 + 20], &[0.0, 0.0, 5.0, 0.0], "block 1 reads block 0");
        // the shown mask (1-based, the user's list) is found in its block
        assert_eq!(overlay_block(&[user.clone(), sky.clone()], 1), 2, "the user's mask is the second block");
        assert_eq!(overlay_block(&[user.clone(), sky.clone()], 2), 1, "the sky the first");
        assert_eq!(overlay_block(&[user.clone(), sky.clone()], 0), 0, "none stays none");
        assert_eq!(overlay_block(&[user.clone(), sky.clone()], 9), 9, "past the end is left to the shader's own check");
        assert_eq!(packed[3], 1.0, "block 0 (the sky) is read by a later block, so it keeps its alpha");
        assert_eq!(packed[b1 + 3], 0.0, "block 1 is read by nobody");
        assert_eq!(pack(&[sky.clone(), sky.clone()])[3], 0.0, "no references, nothing kept");
        // a reference to nothing or round a cycle packs as 255
        let lone = pack(&[mask(vec![reference(NO_MASK)])]);
        assert_eq!(lone[16 + 3], 255.0);
        let ring = pack(&[mask(vec![reference(1)]), mask(vec![reference(0)])]);
        let slots: Vec<f32> = (0..2).map(|k| ring[k * BLOCK_FLOATS + 16 + 3]).collect();
        assert!(slots.contains(&255.0), "the back edge reads nothing: {slots:?}");
    }

    #[test]
    fn packing_puts_each_mask_in_its_block_and_leaves_the_rest_zero() {
        let mut m = mask(vec![lum(0.25, 0.05, 0.75, 0.1)]);
        m.invert = true;
        m.amount = 0.5;
        m.components[0].invert = true;
        m.local.exposure = 0.5;
        m.local.clarity = -0.2;
        let packed = pack(&[m.clone(), mask(vec![lum(0.0, 0.0, 1.0, 0.0)])]);
        assert_eq!(packed.len(), BUFFER_FLOATS);
        assert_eq!(&packed[0..4], &[0.5, 1.0, 1.0, 0.0], "head: amount, invert, components");
        assert_eq!(packed[4], 0.5, "exposure");
        assert_eq!(packed[15], -0.2, "clarity is the last of the local rows");
        assert_eq!(packed[BLOCK_TAIL], 0.0, "Smooth is off");
        let mut sm = m.clone();
        sm.local.smooth = 0.6;
        assert_eq!(pack(&[sm])[BLOCK_TAIL], 0.6, "Smooth is the first float of the block's last row");
        assert_eq!(&packed[16..20], &[0.0, 1.0, 0.0, 0.0], "component: Add, inverted, luminance");
        assert_eq!(&packed[20..24], &[0.25, 0.05, 0.75, 0.1], "its range");
        assert_eq!(packed[BLOCK_FLOATS + 2], 1.0, "the second block has one component");
        assert!(packed[2 * BLOCK_FLOATS..].iter().all(|v| *v == 0.0), "no more masks, no more numbers");
        let many = pack(&vec![m; MAX_MASKS + 3]);
        assert_eq!(many.len(), BUFFER_FLOATS, "masks past the limit are left out");
    }

    fn raster_comp(layer: u32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Raster { layer } }
    }

    #[test]
    fn a_thumbnail_is_drawn_for_a_raster_and_not_for_a_colour_rule() {
        // a 4 x 2 raster, selected on the left half
        let alpha = [255u8, 255, 0, 0, 255, 255, 0, 0];
        let rasters = [Some((4u32, 2u32, &alpha[..]))];
        let mut m = mask(vec![raster_comp(0)]);
        m.amount = 0.2; // Amount is not part of the picture of the selection
        let (w, h, a) = selection_thumb(&[m.clone()], 0, &rasters, 1.5).expect("a raster mask is drawn on the CPU");
        assert_eq!((w, h), thumb_size(1.5));
        assert_eq!((w, h), (96, 64), "96 on the long edge, the picture's shape");
        assert_eq!(a.len(), (w * h) as usize);
        let at = |x: u32, y: u32| a[(y * w + x) as usize];
        assert!(at(5, 30) > 250, "the left is selected: {}", at(5, 30));
        assert!(at(90, 30) < 5, "the right is not: {}", at(90, 30));
        // the mask's invert flips it; a missing raster selects nothing
        let mut inv = m.clone();
        inv.invert = true;
        let (_, _, b) = selection_thumb(&[inv], 0, &rasters, 1.5).unwrap();
        assert!(b[30 * 96 + 5] < 5 && b[30 * 96 + 90] > 250, "inverted");
        let (_, _, none) = selection_thumb(&[m.clone()], 0, &[None], 1.5).unwrap();
        assert!(none.iter().all(|v| *v == 0), "a layer with no raster selects nothing");
        // a brightness rule reads the photo, so there is no CPU thumbnail for it, here or through a reference
        assert!(selection_thumb(&[mask(vec![lum(0.5, 0.0, 1.0, 0.0)])], 0, &[], 1.5).is_none());
        let through = [mask(vec![lum(0.5, 0.0, 1.0, 0.0)]), mask(vec![reference(0)])];
        assert!(reads_pixels(&through, 1) && selection_thumb(&through, 1, &[], 1.5).is_none());
        assert!(!reads_pixels(&[m], 0));
    }

    #[test]
    fn a_gradient_thumbnail_runs_from_full_to_nothing_and_the_shape_follows_the_picture() {
        let grad = Component { op: Op::Add, invert: false, kind: Kind::Linear { x0: 0.5, y0: 0.1, x1: 0.5, y1: 0.9 } };
        let (w, h, a) = selection_thumb(&[mask(vec![grad])], 0, &[], 0.5).expect("a gradient needs no photo");
        assert_eq!((w, h), (48, 96), "a tall picture: 96 on the height");
        assert!(a[2 * w as usize + 24] > 250, "full at the top");
        assert!(a[93 * w as usize + 24] < 5, "nothing at the bottom");
        assert_eq!(thumb_size(f32::NAN), (96, 96), "a shape that is not a number falls back to square");
    }

    /// #934: a mask has 16 components and a photo 16 masks, and all of them pack and count: the 16th component changes the alpha (it
    /// used to be the 5th that was cut), and 16 masks of 16 fill the buffer exactly.
    #[test]
    fn sixteen_components_all_count_and_sixteen_masks_of_sixteen_pack() {
        let ring = |k: usize| Component { op: Op::Add, invert: false, kind: Kind::Radial { cx: 0.05 + 0.05 * k as f32, cy: 0.5, rx: 0.02, ry: 0.02, feather: 0.0, angle: 0.0 } };
        let m = mask((0..MAX_COMPONENTS).map(ring).collect());
        let at = |k: usize| Pixel::default().at([0.05 + 0.05 * k as f32, 0.5], 1.0);
        for k in 0..MAX_COMPONENTS {
            assert!(m.alpha(at(k)) > 0.99, "component {} of {MAX_COMPONENTS} selects its place", k + 1);
        }
        let mut without_last = m.clone();
        without_last.components.pop();
        assert!(without_last.alpha(at(MAX_COMPONENTS - 1)) < 0.01, "and without the 16th that place is not selected");
        let packed = pack(&vec![m.clone(); MAX_MASKS]);
        assert_eq!(packed.len(), BUFFER_FLOATS);
        assert_eq!(BLOCK_FLOATS, 148, "37 vec4s a block: 16 x 148 x 4 bytes is 9.5 KB, far under the 64 KB uniform limit");
        for blk in 0..MAX_MASKS {
            let b = &packed[blk * BLOCK_FLOATS..(blk + 1) * BLOCK_FLOATS];
            assert_eq!(b[2], MAX_COMPONENTS as f32, "block {blk} says it has all sixteen");
            let last = 16 + 8 * (MAX_COMPONENTS - 1);
            assert_eq!(&b[last..last + 3], &[0.0, 0.0, 3.0], "its 16th component is the last ring, a radial");
            assert_eq!(b[last + 4], 0.05 + 0.05 * (MAX_COMPONENTS - 1) as f32, "with its own centre");
        }
    }

    /// #934 Flatten: the grid of a mask of places is its alpha at each cell (no Amount), a colour rule has none, and a raster is read.
    #[test]
    fn the_flatten_grid_is_the_masks_selection_and_not_for_a_colour_rule() {
        let ring = |k: usize| Component { op: Op::Add, invert: false, kind: Kind::Radial { cx: 0.05 + 0.05 * k as f32, cy: 0.5, rx: 0.02, ry: 0.02, feather: 0.5, angle: 0.0 } };
        let mut m = mask((0..MAX_COMPONENTS).map(ring).collect());
        m.amount = 0.3;
        let (w, h) = (300u32, 200u32);
        let g = selection_grid(&[m.clone()], 0, &[], 1.5, w, h).expect("places only");
        assert_eq!(g.len(), (w * h) as usize);
        let mut full = m.clone();
        full.amount = 1.0;
        let mut worst = 0.0f32;
        for y in 0..h {
            for x in 0..w {
                let p = Pixel::default().at([(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32], 1.5);
                worst = worst.max((full.alpha(p) * 255.0 - g[(y * w + x) as usize] as f32).abs());
            }
        }
        assert!(worst < 1.0, "the grid is the mask's alpha to under 1/255: {worst}");
        assert!(selection_grid(&[mask(vec![lum(0.0, 0.0, 1.0, 0.0)])], 0, &[], 1.5, 8, 8).is_none(), "a brightness rule reads the photo");
    }
}

#[cfg(test)]
mod hi_tier_tests {
    use super::*;

    fn raster_mask(layer: u32) -> Mask {
        Mask { invert: false, amount: 1.0, components: vec![Component { op: Op::Add, invert: false, kind: Kind::Raster { layer } }], points: Vec::new(), local: Local::default() }
    }

    /// #861: with no hi raster, `pack_tiered` is `pack` byte for byte (the 1024 layers' packing is unchanged).
    #[test]
    fn packing_with_no_hi_raster_is_the_packing_there_always_was() {
        let ms = [raster_mask(0), raster_mask(5), raster_mask(u32::MAX)];
        assert_eq!(pack(&ms), pack_tiered(&ms, &[None; MAX_RASTERS]));
        assert_eq!(pack(&ms)[16 + 3], 0.0, "layer 0 is packed as 0");
    }

    /// #861: a hi raster packs the hi layer (HI_BASE + slot) and its own size beside it; the others stay as they were.
    #[test]
    fn a_hi_raster_packs_its_slot_and_its_own_size() {
        let ms = [raster_mask(0), raster_mask(1)];
        let mut hi = [None; MAX_RASTERS];
        hi[1] = Some((1u32, 2048u32, 1366u32));
        let p = pack_tiered(&ms, &hi);
        let comp = |blk: usize| &p[blk * BLOCK_FLOATS + 16..blk * BLOCK_FLOATS + 24];
        assert_eq!(comp(0)[3], 0.0, "a 1024 layer keeps its number");
        assert_eq!(comp(0)[6..8], [0.0, 0.0], "and has no size");
        assert_eq!((comp(1)[2], comp(1)[3]), (4.0, (HI_BASE + 1) as f32), "a hi raster is kind 4 on layer HI_BASE + slot");
        assert_eq!(comp(1)[6..8], [2048.0, 1366.0], "with its own size");
    }
}

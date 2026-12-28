// Shared per-pixel colour pipeline: white balance, exposure, tone,
// contrast, tone curve, Texture/Clarity/Dehaze/Encrisp, and colour boost.
// Concatenated (by Rust, at shader-module build time -- see `display_pipeline` and `HistogramPass::new` in lib.rs)
// onto both display.wgsl's fragment shader and histogram.wgsl's compute
// shader, so the histogram always reflects exactly what's on screen instead
// of drifting from a hand-duplicated copy of this math. Position-dependent
// effects (vignette, orientation swizzle, letterboxing) are NOT here
// -- they belong to display.wgsl only, since a content histogram shouldn't
// move because of corner shading.

// The edge-aware base plane (#650, guided.wgsl): the log2 luminance of the working image smoothed
// along edges, at most about 1024 px on its long side, sampled bilinear over the frame. A stand-in
// of one texel holding -1000 means there is none (a preview, a failed build).
@group(0) @binding(5) var base_img: texture_2d<f32>;

// Smooth's field (#907, smooth.wgsl / smooth.rs): a coarse plane over the whole picture, red = log2 of the broad luminance of the lit mask, green =
// the feathered weight M (0 where no mask has Smooth; a stand-in of one zero texel means none).
@group(0) @binding(10) var smooth_img: texture_2d<f32>;

// How much brighter the pixel's local surroundings are than the pixel itself (>1 for a pixel in a
// bright neighbourhood darker than it), set by graded_color for this invocation and read by `tone`
// and `top_tone`: Highlights and Shadows weigh `luma(c) * G_RATIO`, the pixel's own luminance
// scaled to its local base, so the gain follows the neighbourhood (edge-aware) and the detail
// inside it keeps its contrast. 1.0 = weigh the pixel by itself, as before the plane existed.
var<private> G_RATIO: f32 = 1.0;

struct Params {
    // x: exposure (EV), y: contrast, zw: letterbox scale
    ev_contrast: vec4<f32>,
    // x: orientation, y: temp, z: tint, w: saturation
    orient_wb_sat: vec4<f32>,
    // x: vibrance, y: highlights, z: shadows, w: whites
    vib_tone: vec4<f32>,
    // x: blacks, y: curve highlights, z: curve lights, w: curve darks
    blacks_curve: vec4<f32>,
    // x: curve shadows, y: vignette amount, z: vignette midpoint, w: vignette feather
    curve_vig: vec4<f32>,
    // x: vignette roundness, y: the histogram's sample stride (histogram.wgsl;
    // written by every histogram read, 1 = every texel, 0 on every draw: the
    // display and everything else leave it alone), z: unused, w: preview flag
    // (1 = blit the embedded preview untouched)
    vig_misc: vec4<f32>,
    // x: texture, y: clarity, z: dehaze, w: dehaze_adaptive ("Encrisp")
    tex_clarity_dehaze: vec4<f32>,
    // The EFFECTIVE crop rect in display space (post-EXIF-orientation), as
    // origin + size in 0..1 — already shrunk on the Rust side so that, once
    // rotated by the straighten angle, it still lies inside the image
    // (PipelineParams::effective_crop). xy: origin, zw: size.
    crop: vec4<f32>,
    // x: cos(straighten), y: sin(straighten), z: image display aspect (w/h),
    // w: packed flags — bit 0 flip H, bit 1 flip V, bit 2 draw the crop guides.
    // The histogram reads the straighten, flip bits and aspect too, to count
    // only the pixels inside the crop (histogram.wgsl inside_crop).
    geom: vec4<f32>,
    // Zoom (display only). The part of the output frame this pane shows, as
    // origin + size in frame space (0..1); (0,0,1,1) is the whole frame.
    view: vec4<f32>,
    // Zoom trail (display only): a rectangle to outline, in frame space — the
    // area the next zoom level shows. zw <= 0 means no outline.
    outline: vec4<f32>,
    // Zoom trail size label (display only). x, y: glyph codes, six 4-bit codes
    // each (0-9 digits, 10 '×', 11 space, 15 end); z: px per font pixel;
    // w: 1 = this draw is a label band, not the photo.
    label: vec4<f32>,
    // The label band, in framebuffer px (x, y, w, h).
    band: vec4<f32>,
    // Display only: where the full-resolution window (display.wgsl's
    // `detail_img`) sits on the working image, origin + size in 0..1. Size
    // zero = this draw has none.
    detail: vec4<f32>,
    // Display only: capture sharpening. x: amount (0..1.5), yz: radius in
    // texture coordinates (u, v), w: masking (0..1).
    sharpen: vec4<f32>,
    // The zoom badge's glyphs (#958): six-bit codes, four to a float, 63 ends the text; read when label.w is 2.
    badge_a: vec4<f32>,
    badge_b: vec4<f32>,
    badge_c: vec4<f32>,
    // HSL (#79; hsl_grade.rs HslGrade::rows): Hue, Saturation and Luminance of the eight bands, -1..1, red to magenta: the first four in `_a`, the
    // last four in `_b`.
    hsl_hue_a: vec4<f32>,
    hsl_hue_b: vec4<f32>,
    hsl_sat_a: vec4<f32>,
    hsl_sat_b: vec4<f32>,
    hsl_lum_a: vec4<f32>,
    hsl_lum_b: vec4<f32>,
    // Colour grading: each wheel as (direction a, direction b in OKLab, saturation 0..1, luminance -1..1).
    grade_shadows: vec4<f32>,
    grade_midtones: vec4<f32>,
    grade_highlights: vec4<f32>,
    grade_global: vec4<f32>,
    // x: Blending 0..1, y: Balance -1..1, z: 1 when any HSL or grading value is set (0 skips the pass), w: unused.
    grade_misc: vec4<f32>,
    // Lens correction (#604; lens.rs `LensCorrection::rows`; all zero = none).
    // x: distortion model (0 none, 1 poly3, 2 poly5, 3 ptlens), yzw: its k.
    lens_dist: vec4<f32>,
    // x: radius scale (lens crop over camera crop), y: zoom (>= 1), z: frame
    // aspect (w/h of the texture), w: bits 1 TCA, 2 vignetting, 4 distortion.
    lens_geom: vec4<f32>,
    // Red and blue channel radial scale v + c*r + b*r^2, as (v, c, b, unused).
    lens_tca_r: vec4<f32>,
    lens_tca_b: vec4<f32>,
    // Vignetting k1, k2, k3 (unused w).
    lens_vig: vec4<f32>,
    // Masks (#147): x: how many (masks.rs MAX_MASKS at most), y: the mask the display
    // draws as an overlay, counting from 1 (0 = none; display only), plus 256 x the overlay's style
    // bits (#855: 1 heat map instead of red, 2 the photo under it desaturated, 4 the mask's alpha
    // alone as grey: what the coverage readback draws), z: the picture's
    // EXIF orientation and w: its aspect so oriented (the gradients' space, without the
    // user's quarter-turns).
    masks: vec4<f32>,
    // Display only: the linear colour around the photo and between panes (#1185); w unused.
    surround: vec4<f32>,
};

@group(0) @binding(0) var img: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> params: Params;

// Lens correction helpers shared with the histogram (#604): the frame's size in
// half-shorter-side units, and the vignetting gain, which is tonal and so is
// counted by the histogram too (the geometry is not: it moves pixels, not tones).
fn lens_units() -> vec2<f32> {
    let aspect = max(params.lens_geom.z, 1e-3);
    return select(vec2<f32>(1.0, 1.0 / aspect), vec2<f32>(aspect, 1.0), aspect >= 1.0) * 2.0;
}

// What the source pixel at `src` is multiplied by to undo the lens's falloff:
// radius 1 at the frame's corner.
fn lens_vignette_gain(src: vec2<f32>) -> f32 {
    let u = lens_units();
    let d = (src - vec2<f32>(0.5)) * u;
    let r2 = dot(d, d) / max(dot(u, u) * 0.25, 1e-6);
    let k = params.lens_vig.xyz;
    let falloff = 1.0 + k.x * r2 + k.y * r2 * r2 + k.z * r2 * r2 * r2;
    return 1.0 / max(falloff, 0.05);
}

const REC709 = vec3<f32>(0.2126, 0.7152, 0.0722);

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, REC709);
}

// White balance as channel gain. An approximation: real temperature works
// through the camera matrix and an illuminant model, so this is warmer/cooler
// rather than a true Kelvin value.
fn white_balance(c: vec3<f32>, temp: f32, tint: f32) -> vec3<f32> {
    let t = temp * 0.3;
    let g = tint * 0.3;
    let gain = vec3<f32>(1.0 + t + g * 0.15, 1.0 - g, 1.0 - t + g * 0.15);
    return c * max(gain, vec3<f32>(0.02));
}

// Highlights / Shadows recover or open a weighted part of the range; Whites /
// Blacks move the endpoints, which is why pulling Blacks down crushes.
fn tone(c: vec3<f32>, highlights_in: f32, shadows_in: f32, whites_in: f32, blacks_in: f32) -> vec3<f32> {
    var col = c;
    let l = luma(col);
    // A raw's Highlights and Whites act after its default look, on what is
    // shown (see `top_tone`): before it, scene 0.3 to 1.0 is squeezed into the
    // top 20 display levels and the sliders moved a raw by a few levels.
    let raw_look = ((i32(params.geom.w) >> 5) & 1) == 1;
    // A raw's Blacks, Shadows, Highlights and Whites act after its look, as Lightroom's measured effect:
    // `lr_lift` in display_encode (#543).
    let highlights = select(highlights_in, 0.0, raw_look);
    let whites = select(whites_in, 0.0, raw_look);
    let blacks = select(blacks_in, 0.0, raw_look);
    let shadows = select(shadows_in, 0.0, raw_look);

    let lb = l * G_RATIO; // the local brightness the weights read (#650)
    let hw = smoothstep(0.35, 1.0, lb);
    let sw = 1.0 - smoothstep(0.0, 0.55, lb);
    col = col * exp2(highlights * hw * 1.2);
    col = col * exp2(shadows * sw * 1.2);

    let ww = smoothstep(0.5, 1.0, luma(col));
    col = col * (1.0 + whites * 0.6 * ww);
    let bw = 1.0 - smoothstep(0.0, 0.35, luma(col));
    col = col + vec3<f32>(blacks * 0.12 * bw);

    return max(col, vec3<f32>(0.0));
}

// ---- Lightroom's Light sliders as measured (crates/pipeline/src/lr_tone.rs, todo #543) -------------------
// For a raw the five Light sliders act after its default look, on what the screen shows: a table of how many
// display levels Lightroom moved a pixel, by slider value and by the pixel's display luma, read from a texture
// (binding 8: 9 tones wide, each slider 11 value rows tall, the five stacked in the order below) and applied as
// one neutral lift. The value rows are 0.2 apart from -1 to 1. A test pins the order and the tone knots.
@group(0) @binding(8) var lr_tbl: texture_2d<f32>;
const LR_ROW_BLACKS = 0;
const LR_ROW_SHADOWS = 11;
const LR_ROW_HIGHLIGHTS = 22;
const LR_ROW_WHITES = 33;
const LR_ROW_CONTRAST = 44;
const LR_ROW_VIBRANCE = 55;
const LR_ROW_SATURATION = 66;
var<private> LR_SAT_Y: array<f32, 9> = array<f32, 9>(0.05, 0.15, 0.25, 0.375, 0.575, 0.85, 0.9, 0.95, 1.0);
var<private> LR_TONE_Y: array<f32, 9> = array<f32, 9>(
    0.031373, 0.094118, 0.188235, 0.313725, 0.439216, 0.564706, 0.690196, 0.815686, 0.941176,
);

// One value row of a table at tone `y`: linear between the tone knots, held at the ends.
fn lr_row(base: i32, r: i32, y: f32) -> f32 {
    let yy = clamp(y, LR_TONE_Y[0], LR_TONE_Y[8]);
    var j = 0;
    for (var k = 0; k < 7; k = k + 1) {
        if (yy > LR_TONE_Y[k + 1]) { j = k + 1; }
    }
    let ty = clamp((yy - LR_TONE_Y[j]) / (LR_TONE_Y[j + 1] - LR_TONE_Y[j]), 0.0, 1.0);
    let a = textureLoad(lr_tbl, vec2<i32>(j, base + r), 0).r;
    let b = textureLoad(lr_tbl, vec2<i32>(j + 1, base + r), 0).r;
    return mix(a, b, ty);
}

// One value row of a colour table at HSV saturation `s`: the same, over the saturation knots.
fn lr_row_sat(base: i32, r: i32, s: f32) -> f32 {
    let ss = clamp(s, LR_SAT_Y[0], LR_SAT_Y[8]);
    var j = 0;
    for (var k = 0; k < 7; k = k + 1) {
        if (ss > LR_SAT_Y[k + 1]) { j = k + 1; }
    }
    let ts = clamp((ss - LR_SAT_Y[j]) / (LR_SAT_Y[j + 1] - LR_SAT_Y[j]), 0.0, 1.0);
    let a = textureLoad(lr_tbl, vec2<i32>(j, base + r), 0).r;
    let b = textureLoad(lr_tbl, vec2<i32>(j + 1, base + r), 0).r;
    return mix(a, b, ts);
}

// The change of HSV saturation at slider value `v` for a pixel of saturation `s`.
fn lr_effect_sat(base: i32, v_in: f32, s: f32) -> f32 {
    let pos = (clamp(v_in, -1.0, 1.0) + 1.0) * 5.0;
    let i = min(i32(floor(pos)), 9);
    let tv = pos - f32(i);
    return mix(lr_row_sat(base, i, s), lr_row_sat(base, i + 1, s), tv);
}

// The effect at slider value `v` and display luma `y`, as a share of 255.
fn lr_effect(base: i32, v_in: f32, y: f32) -> f32 {
    let pos = (clamp(v_in, -1.0, 1.0) + 1.0) * 5.0;
    let i = min(i32(floor(pos)), 9);
    let tv = pos - f32(i);
    return mix(lr_row(base, i, y), lr_row(base, i + 1, y), tv);
}

fn srgb_decode_vec(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// Vibrance and Saturation of a raw: Lightroom's measured change of HSV saturation (of the displayed colour), by
// the saturation the pixel has, applied by scaling the pixel's distance from its brightest channel, so its hue and
// brightness stay. Pixels darker than about 24/255 are left (their saturation is noise), except towards -100, which is grey everywhere: eased in from -90 (#1146).
fn lr_colour(col: vec3<f32>, vib: f32, sat: f32) -> vec3<f32> {
    let enc = srgb_encode(col);
    let mx = max(max(enc.r, enc.g), enc.b);
    let mn = min(min(enc.r, enc.g), enc.b);
    let s = select(0.0, (mx - mn) / mx, mx > 1e-4);
    let w = smoothstep(0.06, 0.1, mx);
    let ds = (lr_effect_sat(LR_ROW_VIBRANCE, vib, s) + lr_effect_sat(LR_ROW_SATURATION, sat, s)) * w;
    let s2 = mix(clamp(s + ds, 0.0, 1.0), 0.0, clamp((-sat - 0.9) * 10.0, 0.0, 1.0));
    let k = select(1.0, s2 / s, s > 1e-4);
    let out_enc = vec3<f32>(mx) - (vec3<f32>(mx) - enc) * k;
    return max(srgb_decode_vec(out_enc), vec3<f32>(0.0));
}

fn srgb_decode_scalar(x: f32) -> f32 {
    return select(pow((x + 0.055) / 1.055, 2.4), x / 12.92, x <= 0.04045);
}

// Move the display luma of `col` (display-linear) by `delta` display levels (as a share of 255), neutrally:
// the same linear amount on every channel, as a black point moves, so a lift desaturates a little.
fn lr_lift(col: vec3<f32>, delta: f32) -> vec3<f32> {
    let l = luma(col);
    let y = srgb_scalar(clamp(l, 0.0, 1.0));
    let l2 = srgb_decode_scalar(clamp(y + delta, 0.0, 1.0));
    return max(col + vec3<f32>(l2 - l), vec3<f32>(0.0));
}

// Highlights and Whites for a raw, applied to display-linear colour after the
// default look, with the same bands as `tone` (Highlights over 0.35..1, Whites
// over 0.5..1) and strengths fitted for that domain: +100 lifts the upper
// mid-tones about 20 to 26 display levels and -100 lowers them about 40 to 50.
const RAW_HIGHLIGHTS_STRENGTH = 0.8;
const RAW_WHITES_STRENGTH = 0.4;
fn top_tone(c: vec3<f32>, highlights: f32, whites: f32) -> vec3<f32> {
    var col = c;
    let hw = smoothstep(0.35, 1.0, luma(col) * G_RATIO);
    col = col * exp2(highlights * hw * RAW_HIGHLIGHTS_STRENGTH);
    let ww = smoothstep(0.5, 1.0, luma(col));
    col = col * (1.0 + whites * RAW_WHITES_STRENGTH * ww);
    return max(col, vec3<f32>(0.0));
}

// Parametric tone curve: four region sliders, each a smooth bump over its own
// slice of the range, summed as a multiplier in log space.
fn parametric_curve(c: vec3<f32>, hi: f32, lights: f32, darks: f32, shadows: f32) -> vec3<f32> {
    let l = clamp(luma(c), 0.0, 1.0);
    let w_sh = 1.0 - smoothstep(0.0, 0.35, l);
    let w_dk = smoothstep(0.0, 0.3, l) * (1.0 - smoothstep(0.3, 0.6, l));
    let w_lt = smoothstep(0.35, 0.65, l) * (1.0 - smoothstep(0.65, 0.9, l));
    let w_hi = smoothstep(0.6, 1.0, l);
    let ev = hi * w_hi + lights * w_lt + darks * w_dk + shadows * w_sh;
    return c * exp2(ev * 0.8);
}

// Saturation scales flatly away from grey. Vibrance leans on pixels that are
// not already saturated, so skin and sky lift without reds going neon.
fn color_boost(c: vec3<f32>, sat: f32, vib: f32) -> vec3<f32> {
    var col = c;

    let mx = max(col.r, max(col.g, col.b));
    let mn = min(col.r, min(col.g, col.b));
    let chroma = select(0.0, (mx - mn) / max(mx, 1e-4), mx > 1e-4);
    let vib_gain = 1.0 + vib * (1.0 - clamp(chroma, 0.0, 1.0));
    let l1 = luma(col);
    col = mix(vec3<f32>(l1), col, max(vib_gain, 0.0));

    let l2 = luma(col);
    col = mix(vec3<f32>(l2), col, max(1.0 + sat, 0.0));
    return col;
}

// ---- HSL and colour grading (#79; crates/pipeline/src/hsl_grade.rs is the CPU twin and pins these constants) -----------------------------
// Lightroom's eight-band Hue / Saturation / Luminance and its Shadows, Midtones, Highlights and Global wheels with Blending and Balance, in
// OKLab on display-linear colour. A colour with no chroma has no hue, so HSL leaves a grey alone. The numbers marked CALIBRATE in hsl_grade.rs are
// first estimates, to be fitted to Lightroom's own exports (#895).
var<private> HSL_BAND_HUE: array<f32, 8> = array<f32, 8>(29.23, 52.78, 109.77, 142.5, 194.77, 264.05, 293.77, 328.36);
const HSL_HUE_SHIFT_DEG = 25.0;
const HSL_LUM_STOPS = 1.2;
const HSL_GATE_LO = 0.005;
const HSL_GATE_HI = 0.04;
const GRADE_TINT_CHROMA = 0.1;
const GRADE_LUM_LIFT = 0.12;
const GRADE_EDGE_SHADOW = 0.4;
const GRADE_EDGE_HIGHLIGHT = 0.7;
const GRADE_BALANCE_SHIFT = 0.15;
const GRADE_FADE_MIN = 0.04;
const GRADE_FADE_MAX = 0.3;

fn oklab_from_linear(c: vec3<f32>) -> vec3<f32> {
    let l = pow(max(0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b, 0.0), 1.0 / 3.0);
    let m = pow(max(0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b, 0.0), 1.0 / 3.0);
    let s = pow(max(0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b, 0.0), 1.0 / 3.0);
    return vec3<f32>(
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    );
}

fn linear_from_oklab(lab: vec3<f32>) -> vec3<f32> {
    let l = lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z;
    let m = lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z;
    let s = lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z;
    let l3 = l * l * l;
    let m3 = m * m * m;
    let s3 = s * s * s;
    return vec3<f32>(
        4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
        -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
        -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3,
    );
}

// A mask's Hue (#938; masks.rs rotate_hue is the CPU twin): the colour's OKLCH hue turned by `deg` degrees, lightness and chroma kept. 0 is skipped outright,
// so a picture with no Hue anywhere draws the bytes it always drew.
fn hue_rotate(c: vec3<f32>, deg: f32) -> vec3<f32> {
    if (abs(deg) < 0.0001) {
        return c;
    }
    let lab = oklab_from_linear(max(c, vec3<f32>(0.0)));
    let k = radians(deg);
    let cs = cos(k);
    let sn = sin(k);
    return max(linear_from_oklab(vec3<f32>(lab.x, lab.y * cs - lab.z * sn, lab.y * sn + lab.z * cs)), vec3<f32>(0.0));
}

// A band's value from a pair of rows: bands 0..3 are in the first, 4..7 in the second.
fn hsl_band_value(a: vec4<f32>, b: vec4<f32>, i: u32) -> f32 {
    return select(b[i - 4u], a[i], i < 4u);
}

fn hsl_band_weights(hue_deg: f32) -> array<f32, 8> {
    var w: array<f32, 8>;
    for (var i = 0u; i < 8u; i = i + 1u) {
        w[i] = 0.0;
    }
    for (var i = 0u; i < 8u; i = i + 1u) {
        let c0 = HSL_BAND_HUE[i];
        var c1 = HSL_BAND_HUE[(i + 1u) % 8u];
        if (c1 <= c0) {
            c1 = c1 + 360.0;
        }
        var h = hue_deg - 360.0 * floor(hue_deg / 360.0);
        if (h < c0) {
            h = h + 360.0;
        }
        if (h >= c0 && h < c1) {
            let t = (h - c0) / (c1 - c0);
            let a = 0.5 * (1.0 + cos(3.14159265 * t));
            w[i] = w[i] + a;
            w[(i + 1u) % 8u] = w[(i + 1u) % 8u] + (1.0 - a);
        }
    }
    return w;
}

/// How much each band would move this colour (#1081): its weight by hue, times the chroma gate that keeps a grey out of every band. The same two
/// factors `hsl_grade` multiplies a band's sliders by.
fn hsl_band_share_weights(c: vec3<f32>) -> array<f32, 8> {
    let lab = oklab_from_linear(c);
    var w = hsl_band_weights(degrees(atan2(lab.z, lab.y)));
    let gate = smoothstep(HSL_GATE_LO, HSL_GATE_HI, length(lab.yz));
    for (var i = 0u; i < 8u; i = i + 1u) {
        w[i] = w[i] * gate;
    }
    return w;
}

fn hsl_grade(c: vec3<f32>) -> vec3<f32> {
    if (params.grade_misc.z < 0.5) {
        return c;
    }
    var lab = oklab_from_linear(c);
    // HSL: the bands by the colour's hue.
    var chroma = length(lab.yz);
    let hue0 = atan2(lab.z, lab.y);
    let w = hsl_band_weights(degrees(hue0));
    var dh = 0.0;
    var ds = 0.0;
    var dl = 0.0;
    for (var i = 0u; i < 8u; i = i + 1u) {
        dh = dh + w[i] * hsl_band_value(params.hsl_hue_a, params.hsl_hue_b, i);
        ds = ds + w[i] * hsl_band_value(params.hsl_sat_a, params.hsl_sat_b, i);
        dl = dl + w[i] * hsl_band_value(params.hsl_lum_a, params.hsl_lum_b, i);
    }
    let gate = smoothstep(HSL_GATE_LO, HSL_GATE_HI, chroma);
    let hue = hue0 + radians(dh * HSL_HUE_SHIFT_DEG);
    chroma = chroma * max(1.0 + ds, 0.0);
    // Luminance: the colour's light times 2^stops is one factor on all three OKLab terms (they are linear in the cube root of the light).
    let k = exp2(HSL_LUM_STOPS * dl * gate / 3.0);
    lab = vec3<f32>(lab.x * k, chroma * cos(hue) * k, chroma * sin(hue) * k);
    // Grading: the zones by the lightness now.
    let fade = GRADE_FADE_MIN + (GRADE_FADE_MAX - GRADE_FADE_MIN) * clamp(params.grade_misc.x, 0.0, 1.0);
    let shift = GRADE_BALANCE_SHIFT * clamp(params.grade_misc.y, -1.0, 1.0);
    let e1 = GRADE_EDGE_SHADOW - shift;
    let e2 = GRADE_EDGE_HIGHLIGHT - shift;
    let ws = 1.0 - smoothstep(e1 - fade, e1 + fade, lab.x);
    let wh = smoothstep(e2 - fade, e2 + fade, lab.x);
    let wm = max(1.0 - ws - wh, 0.0);
    let total = max(ws + wm + wh, 1e-6);
    let weights = vec4<f32>(ws / total, wm / total, wh / total, 1.0);
    var wheels = array<vec4<f32>, 4>(params.grade_shadows, params.grade_midtones, params.grade_highlights, params.grade_global);
    for (var z = 0u; z < 4u; z = z + 1u) {
        let wz = weights[z];
        let sat = wheels[z].z;
        lab.y = lab.y + wz * sat * GRADE_TINT_CHROMA * wheels[z].x;
        lab.z = lab.z + wz * sat * GRADE_TINT_CHROMA * wheels[z].y;
        lab.x = lab.x + wz * wheels[z].w * GRADE_LUM_LIFT;
    }
    return max(linear_from_oklab(lab), vec3<f32>(0.0));
}

// Mip levels the blur pyramid samples at. MIP_LEVELS in lib.rs is 9 (levels
// 0..8) and textureSampleLevel clamps a read above 8 to 8. The display adds
// `view_lod` (below) to the Texture and Clarity levels, so Clarity (5) follows
// the screen up to a `view_lod` of 3 (the picture shown 8x smaller than the
// working image) and Texture (2) up to 6 (64x smaller); beyond that their blur
// stays at level 8. The other levels do not move with the screen.
const LOD_TEXTURE = 2.0;
const LOD_CLARITY = 5.0;
const LOD_DEHAZE_LOCAL = 3.0;
const LOD_DEHAZE_SHARP = 1.0;
const LOD_ATMOSPHERE = 6.0;

// How many mip levels coarser than the working image the picture is being
// drawn: 0 at 1:1 or zoomed in, 2 when it is shown four times smaller. The
// display shader sets it per fragment; the histogram, which has no screen,
// leaves it 0. The screen draws the pixel itself from that level, so the
// local-contrast blur is read `view_lod` levels above its own, to stay the same
// number of levels coarser than the pixel up to the top level of the chain (a
// blur at a fixed level is the pixel itself once the picture is shown that
// small).
var<private> view_lod: f32 = 0.0;

// Edge-aware refinement of the local dark-channel estimate, standing in for
// a full guided filter (He, Sun & Tang's own recommended follow-up to plain
// DCP, and what production dehazers -- e.g. the DCP+guided-filter fusion in
// image-dehazing accelerator research -- actually ship). A patch-averaged
// (coarse-LOD) dark channel bleeds across strong edges: a dark subject
// against a bright hazy sky gets a blended, wrong transmission value for a
// few pixels near the boundary, which shows up as a halo. Where the coarse
// and a sharper sample disagree a lot (a real edge crossing this patch),
// trust the sharper one instead; in flat regions the two agree anyway, so
// the coarse (smoother, less patch-noise) value wins. That's the same
// trust-by-local-structure logic a guided filter encodes via local
// variance, done here with one extra mip tap instead of a separate
// box-filter pass.
fn edge_aware_dark(suv: vec2<f32>) -> f32 {
    // the pyramid carries what is below black too (#999): the dark channel and the edge read light >= 0, as before
    let coarse = max(textureSampleLevel(img, samp, suv, LOD_DEHAZE_LOCAL).rgb, vec3<f32>(0.0));
    let sharp = max(textureSampleLevel(img, samp, suv, LOD_DEHAZE_SHARP).rgb, vec3<f32>(0.0));
    let dark_coarse = min(coarse.r, min(coarse.g, coarse.b));
    let dark_sharp = min(sharp.r, min(sharp.g, sharp.b));
    let edge = distance(coarse, sharp);
    // Trusting the sharp sample fully AT an edge feeds real scene contrast
    // into the transmission estimate -- not haze density -- which is what
    // reads as "harsh"/over-corrected right at edges. Cap how far this can
    // pull and widen the ramp so the handoff is gradual, not a hard flip.
    let trust_sharp = smoothstep(0.04, 0.30, edge) * 0.5;
    return mix(dark_coarse, dark_sharp, trust_sharp);
}

// Local-contrast ratio at a given blur radius (base LOD, plus `view_lod`): >1
// on the bright side of an edge, <1 on the dark side, ~1 in flat regions.
// Built from the RAW image sample (`raw_luma`) rather than the already-toned
// `c`, so it is unaffected by white balance/exposure -- both are uniform
// scalings that cancel out of the ratio -- then applied multiplicatively to the
// toned pixel. That avoids needing a second blur pyramid built in tone-mapped
// space.
fn local_contrast_ratio(raw_luma: f32, suv: vec2<f32>, lod: f32) -> f32 {
    let blurred = textureSampleLevel(img, samp, suv, lod + view_lod).rgb;
    let bl = max(luma(blurred), 0.0); // the blur may sit below black now (#999)
    return clamp((raw_luma + 0.003) / (bl + 0.003), 0.2, 5.0);
}

// How hard Texture and Clarity +100 push the local contrast ratio. Each
// multiplies the pixel by `pow(r, amount * gain)`, r being the pixel over its
// blur (clamped 0.2..5): the same slope as a linear mix near r = 1, but always
// positive, so a thin dark edge gets darker, and a bright spot over a dark blur
// gets softer at a negative amount, without being cut to black (a linear mix
// toward r = 5 at a negative amount goes below zero). Clarity's gain is also
// scaled by its midtone weight.
const CLARITY_GAIN = 1.0;

// Texture ABOVE zero (#823, #799). Up to the slider's +100 the gain is TEXTURE_GAIN times the amount, and TEXTURE_GAIN is the number at which +100 is
// Lightroom's +100: measured at 1:1 against its exports (4096 and 2048 px wide, the bird and the sunrise, local contrast at sigma 1, 2 and 4) the
// effect is 1.05 times Lightroom's on average (2026-11-08; 1.2-1.7 on the bird, 0.5-0.7 on the sunrise), so 0.30 stays. Storylight's +100 used to
// be a gain of 2.0, four to nine times Lightroom's, so the slider goes on above +100, to TEXTURE_MAX (+500, JW 159: "100 should roughly == 100 so
// our slider would go to 500"), and the gain climbs straight from TEXTURE_GAIN at +100 to TEXTURE_GAIN_TOP at +500, which is that old strength.
const TEXTURE_GAIN = 0.30;
const TEXTURE_GAIN_TOP = 2.0;
const TEXTURE_MAX = 5.0;

fn texture_gain(amount: f32) -> f32 {
    let a = clamp(amount, 0.0, TEXTURE_MAX);
    return select(TEXTURE_GAIN * a, TEXTURE_GAIN + (TEXTURE_GAIN_TOP - TEXTURE_GAIN) * (a - 1.0) / (TEXTURE_MAX - 1.0), a > 1.0);
}

// Texture BELOW zero smooths, and it is not the same arithmetic run backwards (#799). pow(r, -amount * 2) is the blur squared over the pixel: at
// -100 it does not smooth, it turns the detail around the blur (a gain of 1 would be the blur itself), so the finest scale kept all of its local
// contrast (the sunrise's -100: 1.085 of the zero's at sigma 1, Lightroom's 0.71) and the broader ones lost far more than Lightroom's. Lightroom's
// -100 keeps 0.71-0.89 of the local contrast, the same at sigma 1, 2 and 4, so the negative side reads a coarser blur (level 3, eight texels) at
// a small gain. Both were chosen on the CPU from the linear source (tools/lr-calibration/texture_neg_sim.py) and checked on the real render
// (texture_results.txt).
const LOD_TEXTURE_NEG = 3.0;
const TEXTURE_NEG_GAIN = 0.22;

// Texture: fine-radius local contrast, full tonal range. Clarity: wide-radius,
// weighted toward the midtones so it doesn't crush blacks or blow whites. The
// weight is a triangle on the square root of the luma at this point in the
// chain (after exposure, tone, contrast and the curve, before a raw's default
// look), peaking at linear 0.25, which a JPEG shows at about 54% and a raw's
// default look at about 79%.
fn texture_clarity(c: vec3<f32>, raw_luma: f32, suv: vec2<f32>, texture_amt: f32, clarity_amt: f32) -> vec3<f32> {
    var col = c;
    if (texture_amt > 0.001) {
        let r = local_contrast_ratio(raw_luma, suv, LOD_TEXTURE);
        col = col * pow(r, texture_gain(texture_amt));
    } else if (texture_amt < -0.001) {
        let r = local_contrast_ratio(raw_luma, suv, LOD_TEXTURE_NEG);
        col = col * pow(r, clamp(texture_amt, -1.0, 1.0) * TEXTURE_NEG_GAIN);
    }
    if (abs(clarity_amt) > 0.001) {
        let r = local_contrast_ratio(raw_luma, suv, LOD_CLARITY);
        let p = sqrt(clamp(luma(col), 0.0, 1.0));
        let midtone_w = clamp(1.0 - abs(p * 2.0 - 1.0), 0.0, 1.0);
        col = col * pow(r, clamp(clarity_amt, -1.0, 1.0) * CLARITY_GAIN * midtone_w);
    }
    return max(col, vec3<f32>(0.0));
}

// Positive Dehaze, contrast-led: no veil is subtracted, so no tone is pushed to
// zero. Tones below scene white (linear 1.0, where a JPEG is white and a raw's
// default look is at 94%) are pulled down by up to 2 stops at amount 1, the
// pull easing in from 0 at white, and a saturation lift follows that is
// smaller for colours already saturated. Everything at or above 1.0 is left
// alone, so white stays white. One colour ratio scales all three channels, so
// hue is kept; neutrals stay neutral. Per pixel, no camera constants.
fn dehaze_contrast_led(c: vec3<f32>, a: f32) -> vec3<f32> {
    // Stops below the anchor, eased: flat at the anchor, slope 1 further down
    // (the knee is 0.8 stop wide), then bounded by tanh so deep shadows all
    // move the same distance and the curve never reaches zero.
    let y = max(luma(c), 1e-5);
    let below = max(-log2(y), 0.0);
    let eased = below * below / (below + 0.8);
    let stops = 2.0 * tanh(1.2 * eased / 2.0);
    var col = c * exp2(-a * stops);
    let hi = max(col.r, max(col.g, col.b));
    let lo = min(col.r, min(col.g, col.b));
    let chroma = select(0.0, (hi - lo) / max(hi, 1e-4), hi > 1e-4);
    return mix(vec3<f32>(luma(col)), col, 1.0 + 0.4 * a * (1.0 - clamp(chroma, 0.0, 1.0)));
}

// The scene white, tone pivot and veil fade of `dehaze_relative_veil`, the
// numbers measured on four real raws (see the function).
const DEHAZE_B_VEIL = 0.7;              // share of the pixel's darkest channel read as haze at +100
const DEHAZE_B_TONE = 0.5;              // strength of the shadow/mid-tone step at +100, in stops per stop
const DEHAZE_B_WHITE_RAW = 2.0;         // scene white of a raw with the default look (headroom above 1.0)
const DEHAZE_B_WHITE_PLAIN = 1.0;       // scene white of a plain picture
const DEHAZE_B_PIVOT_RAW = 0.12;        // where the tone step turns, raw
const DEHAZE_B_PIVOT_PLAIN = 0.18;      // ... plain
const DEHAZE_B_FADE_RAW_FROM = 0.3;     // raw: the default look's shoulder starts bending the display here
const DEHAZE_B_FADE_RAW_TO = 0.9;
const DEHAZE_B_FADE_PLAIN_FROM = 0.8;   // plain: no shoulder, only the last stretch below white
const DEHAZE_B_FADE_PLAIN_TO = 1.0;

// Positive Dehaze, relative veil (what `dehaze` calls; `dehaze_contrast_led` is
// the other variant, kept to swap back to). It clears more distance. The haze in a pixel is
// taken as a share of its OWN darkest channel, so a neutral is darkened in
// proportion instead of zeroed, a colour loses its white component (more
// saturated, same hue), and white stays where it is. That share fades to
// nothing for pixels whose reach (2*max - min) goes from 0.3 to 0.9 of white
// (a raw; 0.8 to 1.0 for a plain picture): there the default look's shoulder
// already squeezes the display, so stretching chroma only tints near-white sky
// and pushes pastel colours past the sRGB edge. Below that it is the plain
// relative veil. Then a small tone step on the pixel's own brightness (a
// uniform gain: hue untouched): deeper shadows below the pivot, a little lift
// just above it. White and the pivot follow Exposure. `a` is 0..1; returns `c`
// for a = 0.
fn dehaze_relative_veil(c: vec3<f32>, a: f32) -> vec3<f32> {
    if (a <= 0.0) {
        return c;
    }
    let amount = min(a, 1.0);
    let gain = exp2(params.ev_contrast.x);
    let is_raw = ((i32(params.geom.w) >> 5) & 1) == 1;
    let white = select(DEHAZE_B_WHITE_PLAIN, DEHAZE_B_WHITE_RAW, is_raw) * gain;
    let pivot = select(DEHAZE_B_PIVOT_PLAIN, DEHAZE_B_PIVOT_RAW, is_raw) * gain;
    let fade_from = select(DEHAZE_B_FADE_PLAIN_FROM, DEHAZE_B_FADE_RAW_FROM, is_raw) * white;
    let fade_to = select(DEHAZE_B_FADE_PLAIN_TO, DEHAZE_B_FADE_RAW_TO, is_raw) * white;
    let lo = min(c.r, min(c.g, c.b));
    let hi = max(c.r, max(c.g, c.b));
    let reach = 2.0 * hi - lo;
    let keep = 1.0 - smoothstep(fade_from, fade_to, reach);
    let haze = amount * DEHAZE_B_VEIL * keep * min(lo, white);
    var col = (c - vec3<f32>(haze)) / (1.0 - haze / white);
    let u = log2(max(luma(c), 1e-4) / pivot);
    let inv2s2 = select(0.125, 2.0, u > 0.0);
    col = col * exp2(amount * DEHAZE_B_TONE * u * exp(-u * u * inv2s2));
    return max(col, vec3<f32>(0.0));
}

// Dehaze: positive amounts deepen and clean the picture with
// `dehaze_relative_veil` (swap that one call for `dehaze_contrast_led`); negative
// amounts blend toward the veil colour, i.e. add haze back. A share of
// Clarity's wide-radius local contrast rides along either way, since real
// dehaze reads as a midtone punch too. It is the same for every pixel, so it
// can't tell a hazy patch of frame from a clear one right next to it -- see
// `dehaze_adaptive` for that.
fn dehaze(c: vec3<f32>, raw_luma: f32, suv: vec2<f32>, amt: f32) -> vec3<f32> {
    if (abs(amt) < 0.001) {
        return c;
    }
    var col = c;
    // Lightroom's negative Dehaze is about a fifth of what this was: against JW's export of -30 on a sunrise (local
    // contrast 0.83 of the zero render, the darkest 2% lifted 30 levels) ours cut local contrast to 0.40 and lifted
    // the darkest 2% by 102 (#543). Positive Dehaze already matched (contrast 1.12 vs 1.13).
    let a0 = clamp(amt, -1.0, 1.0);
    let a = select(a0, a0 * 0.22, a0 < 0.0);
    if (a > 0.0) {
        col = dehaze_relative_veil(col, a);
    } else {
        let airlight = vec3<f32>(0.9, 0.92, 0.97);
        col = mix(col, airlight, -a * 0.35);
    }
    let r = local_contrast_ratio(raw_luma, suv, LOD_CLARITY);
    col = col * mix(1.0, r, a * 0.25);
    return max(col, vec3<f32>(0.0));
}

// Dark-channel-prior-style haze removal (He, Sun & Tang), approximated from
// the same blur pyramid Clarity uses -- no second texture. Real DCP takes
// min(R,G,B) per pixel and then min-filters that over a patch; here the
// min-filter is stood in for by min-of-CHANNELS on an already-blurred (mip)
// sample, which is smoother than a true local minimum but stays spatially
// adaptive -- the actual point of DCP versus `dehaze`'s single global veil.
// A hazier patch of the frame blurs to something brighter and whiter, so its
// "dark channel" reads higher, transmission reads lower, and it gets more
// correction than a clear patch right next to it in the same frame.
fn dehaze_adaptive(c: vec3<f32>, raw: vec3<f32>, suv: vec2<f32>, amt: f32) -> vec3<f32> {
    if (abs(amt) < 0.001) {
        return c;
    }
    var col = c;
    let a = clamp(amt, -1.0, 1.0);

    // Atmospheric light: a near-global (coarse-LOD), brightened blur sample.
    // Not the true "top 0.1% of the dark channel" search, but adapts to this
    // photo's actual sky/haze colour instead of a fixed constant.
    let coarse = max(textureSampleLevel(img, samp, suv, LOD_ATMOSPHERE).rgb, vec3<f32>(0.0));
    let atmosphere = clamp(coarse * 1.35, vec3<f32>(0.15), vec3<f32>(1.0));
    let a_luma = max(luma(atmosphere), 0.05);

    // Local dark channel (edge-aware refined) and per-pixel transmission. The
    // 0.3 floor on t caps how hard `recovered` can swing at any one pixel --
    // the dividing line for how "harsh" an edge can look, since low t is
    // exactly where a strong edge pushes the dark-channel estimate.
    let dark = edge_aware_dark(suv);
    let omega = 0.85; // keep a little haze -- avoids halos and a flat "cutout" look
    let t = clamp(1.0 - omega * dark / a_luma, 0.3, 1.0);

    if (a > 0.0) {
        let recovered = (raw - atmosphere * (1.0 - t)) / t;
        let raw_l = max(luma(raw), 1e-4);
        let ratio = clamp(luma(recovered) / raw_l, 0.5, 1.8);
        col = col * mix(1.0, ratio, a);
    } else {
        // Negative: blend toward the estimated atmosphere -- adds haze back.
        col = mix(col, atmosphere, -a * 0.5);
    }

    // A share of Clarity's wide-radius local contrast rides along, since
    // real dehaze reads as a midtone punch too.
    let r = local_contrast_ratio(luma(raw), suv, LOD_CLARITY);
    col = col * mix(1.0, r, a * 0.2);
    return max(col, vec3<f32>(0.0));
}

// The power Contrast raises each channel to about middle grey. Above zero it
// is 1 + contrast. Below zero it is 1 / (1 - contrast): the same slope at zero,
// but it only falls to 0.5 at -1, where 1 + contrast would reach 0 and send
// every pixel to the pivot.
fn contrast_exponent(contrast: f32) -> f32 {
    if (contrast >= 0.0) {
        return 1.0 + contrast;
    }
    return 1.0 / (1.0 - contrast);
}

// ---- Masks (#147; crates/pipeline/src/masks.rs is the CPU mirror) -----------------------------
// A mask is up to sixteen components over an alpha, with local sliders. Each mask is one block of
// 37 vec4s (5 + 2 per component, 16 components): head (amount, invert, components), three rows of local sliders, then per component
// (op, invert, kind: 0 luminance, 1 hue) and its four numbers: (lo, lo_feather, hi, hi_feather) for a
// luminance range, (hue centre, width, feather, min saturation) for a hue range.
struct MaskBlock {
    head: vec4<f32>,
    l1: vec4<f32>, // exposure, contrast, highlights, shadows
    l2: vec4<f32>, // whites, blacks, temp, tint
    l3: vec4<f32>, // saturation, vibrance, texture, clarity
    comps: array<vec4<f32>, 32>,
    l4: vec4<f32>, // x: smooth (#907: read by the smooth field's pass, not by the per-pixel adds), y: hue (#938, degrees)
}
struct MaskSet {
    blocks: array<MaskBlock, 16>,
    // the polygon components' points (#936), two to a vec4, all polygons one after another (masks.rs POLY_POOL_POINTS = 2048)
    pts: array<vec4<f32>, 1024>,
    // the Remove tool's guides (#913, spot_guides.rs): [0] (count, selected, 0, 0); then two vec4s a spot; then the brush strokes' points, two to a vec4
    spots: array<vec4<f32>, 385>,
}
@group(0) @binding(6) var<uniform> mask_set: MaskSet;
// The AI masks' rasters (masks.rs `Kind::Raster`): one 1024 x 1024 layer each over the picture's own space.
@group(0) @binding(7) var mask_rasters: texture_2d_array<f32>;
// The hi tier (#861, masks.rs HI_*): a raster stored 2048 on its long side, kept at its own size in the top left corner of a 2048 x 2048 layer.
@group(0) @binding(11) var mask_rasters_hi: texture_2d_array<f32>;

// A raster layer at `p` in the picture's own space, bilinear between texel centres (masks.rs `sample_raster`).
fn raster_alpha(layer: i32, p: vec2<f32>) -> f32 {
    let size = 1024.0;
    let f = clamp(p * size - vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(size - 1.0));
    let i0 = vec2<i32>(floor(f));
    let i1 = min(i0 + vec2<i32>(1), vec2<i32>(1023));
    let t = f - vec2<f32>(i0);
    let a = textureLoad(mask_rasters, i0, layer, 0).r;
    let b = textureLoad(mask_rasters, vec2<i32>(i1.x, i0.y), layer, 0).r;
    let c = textureLoad(mask_rasters, vec2<i32>(i0.x, i1.y), layer, 0).r;
    let d = textureLoad(mask_rasters, i1, layer, 0).r;
    return mix(mix(a, b, t.x), mix(c, d, t.x), t.y);
}

// A hi raster slot at `p` in the picture's own space, bilinear between its own texel centres: the same arithmetic as masks.rs `sample_raster`,
// on a raster of `size` texels held in the corner of the layer.
fn raster_alpha_hi(slot: i32, p: vec2<f32>, size: vec2<f32>) -> f32 {
    let s = max(size, vec2<f32>(1.0));
    let f = clamp(p * s - vec2<f32>(0.5), vec2<f32>(0.0), s - vec2<f32>(1.0));
    let i0 = vec2<i32>(floor(f));
    let i1 = min(i0 + vec2<i32>(1), vec2<i32>(s) - vec2<i32>(1));
    let t = f - vec2<f32>(i0);
    let a = textureLoad(mask_rasters_hi, i0, slot, 0).r;
    let b = textureLoad(mask_rasters_hi, vec2<i32>(i1.x, i0.y), slot, 0).r;
    let c = textureLoad(mask_rasters_hi, vec2<i32>(i0.x, i1.y), slot, 0).r;
    let d = textureLoad(mask_rasters_hi, i1, slot, 0).r;
    return mix(mix(a, b, t.x), mix(c, d, t.x), t.y);
}

// What the masks add to the global sliders at this pixel.
struct LocalAdj {
    ev: f32, contrast: f32, hi: f32, sh: f32, wh: f32, bl: f32,
    temp: f32, tint: f32, sat: f32, vib: f32, tex: f32, cla: f32, smooth_w: f32, hue: f32,
}
var<private> G_LOCAL: LocalAdj = LocalAdj(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
// What the range masks read of this pixel (see apply_masks): luminance, hue in degrees, saturation.
var<private> G_MASK_V: f32 = 0.0;
var<private> G_MASK_H: f32 = 0.0;
var<private> G_MASK_S: f32 = 0.0;
// Each mask's alpha at this pixel, in block order, as apply_masks computes it: a mask that reads another mask reads this.
var<private> G_ALPHA: array<f32, 16>;
// Where this pixel is in the picture's own space (0..1 of the EXIF-oriented, uncropped image; the user's
// quarter-turns are not in it, so a gradient stays on its content when the picture is turned), for the
// gradients; the display and the histogram set it before graded_color.
var<private> G_POS: vec2<f32> = vec2<f32>(0.5, 0.5);
// The colour as it enters the HSL mixer (#1081), written just before `hsl_grade` runs, wherever that is for this file: the Color Mixer's pies and
// its hover overlay measure the colour here, so a band's own sliders cannot change what they show.
var<private> G_HSL_IN: vec3<f32> = vec3<f32>(0.0);

/// Image space -> display space: the inverse of the EXIF swizzle display.wgsl applies. Orientations
/// 2,3,4,5,7 are their own inverse; 6 and 8 are the quarter-turns, and are each other's.
fn to_display(suv: vec2<f32>, o: i32) -> vec2<f32> {
    if (o == 2) { return vec2<f32>(1.0 - suv.x, suv.y); }
    if (o == 3) { return vec2<f32>(1.0 - suv.x, 1.0 - suv.y); }
    if (o == 4) { return vec2<f32>(suv.x, 1.0 - suv.y); }
    if (o == 5) { return vec2<f32>(suv.y, suv.x); }
    if (o == 6) { return vec2<f32>(1.0 - suv.y, suv.x); }
    if (o == 7) { return vec2<f32>(1.0 - suv.y, 1.0 - suv.x); }
    if (o == 8) { return vec2<f32>(suv.y, 1.0 - suv.x); }
    return suv;
}

// smoothstep with a zero-width edge as a step (WGSL leaves smoothstep(e, e, x) undefined).
fn ease_up(e0: f32, e1: f32, x: f32) -> f32 {
    if (e1 <= e0) {
        return select(0.0, 1.0, x >= e0);
    }
    return smoothstep(e0, e1, x);
}
fn ease_down(e0: f32, e1: f32, x: f32) -> f32 {
    if (e1 <= e0) {
        return select(1.0, 0.0, x > e0);
    }
    return 1.0 - smoothstep(e0, e1, x);
}

fn srgb_scalar(x: f32) -> f32 {
    return select(1.055 * pow(x, 1.0 / 2.4) - 0.055, 12.92 * x, x <= 0.0031308);
}

// Hue (degrees) and saturation of a colour, as HSV.
fn hue_sat(c: vec3<f32>) -> vec2<f32> {
    let mx = max(c.r, max(c.g, c.b));
    let mn = min(c.r, min(c.g, c.b));
    let d = mx - mn;
    var h = 0.0;
    if (d > 1e-6) {
        if (mx == c.r) {
            h = (c.g - c.b) / d;
            if (h < 0.0) {
                h = h + 6.0;
            }
        } else if (mx == c.g) {
            h = 2.0 + (c.b - c.r) / d;
        } else {
            h = 4.0 + (c.r - c.g) / d;
        }
        h = h * 60.0;
    }
    return vec2<f32>(h, select(0.0, d / mx, mx > 1e-6));
}

// A point of the polygon pool.
fn poly_point(i: u32) -> vec2<f32> {
    let v = mask_set.pts[i >> 1u];
    return select(v.xy, v.zw, (i & 1u) == 1u);
}

// A polygon's weight at the pixel: the `n` points from `first`, even-odd inside, easing in over `feather` (a fraction of the shorter side)
// from the edge; outside 0. masks.rs `polygon_weight`, line for line.
fn polygon_weight(first: u32, n: u32, feather: f32) -> f32 {
    if (n < 3u) {
        return 0.0;
    }
    let aspect = max(params.masks.w, 1e-6);
    let p = vec2<f32>(G_POS.x * aspect, G_POS.y);
    var inside = false;
    var best = 3.4e38;
    var pj = poly_point(first + n - 1u);
    for (var i = 0u; i < n; i = i + 1u) {
        let pi = poly_point(first + i);
        let a = vec2<f32>(pj.x * aspect, pj.y);
        let b = vec2<f32>(pi.x * aspect, pi.y);
        if ((b.y > p.y) != (a.y > p.y) && p.x < (a.x - b.x) * (p.y - b.y) / (a.y - b.y) + b.x) {
            inside = !inside;
        }
        let ab = b - a;
        let ap = p - a;
        let len2 = dot(ab, ab);
        var t = 0.0;
        if (len2 > 1e-12) {
            t = clamp(dot(ap, ab) / len2, 0.0, 1.0);
        }
        let d = ap - ab * t;
        best = min(best, dot(d, d));
        pj = pi;
    }
    if (!inside) {
        return 0.0;
    }
    let width = max(feather, 0.0) * min(aspect, 1.0);
    if (width <= 0.0) {
        return 1.0;
    }
    return smoothstep(0.0, width, sqrt(best));
}

// Mask `i`'s alpha at a pixel of luminance `v`, hue `h` (degrees) and saturation `s`.
fn mask_alpha(i: u32, v: f32, h: f32, s: f32) -> f32 {
    var a = 0.0;
    let n = min(u32(mask_set.blocks[i].head.z), 16u);
    for (var k = 0u; k < n; k = k + 1u) {
        let ca = mask_set.blocks[i].comps[2u * k];
        let cb = mask_set.blocks[i].comps[2u * k + 1u];
        var w = 0.0;
        if (ca.z < 0.5) {
            w = ease_up(cb.x - cb.y, cb.x, v) * ease_down(cb.z, cb.z + cb.w, v);
        } else if (ca.z < 1.5) {
            var d = abs(h - cb.x) % 360.0;
            d = min(d, 360.0 - d);
            w = ease_down(cb.y, cb.y + cb.z, d) * ease_up(cb.w * 0.5, cb.w, s);
        } else if (ca.z < 2.5) {
            // linear gradient, in a square space (x scaled by the picture's aspect)
            let aspect = max(params.masks.w, 1e-6);
            let ab = vec2<f32>((cb.z - cb.x) * aspect, cb.w - cb.y);
            let ap = vec2<f32>((G_POS.x - cb.x) * aspect, G_POS.y - cb.y);
            let len2 = dot(ab, ab);
            if (len2 >= 1e-9) {
                let t = clamp(dot(ap, ab) / len2, 0.0, 1.0);
                w = 1.0 - t * t * (3.0 - 2.0 * t);
            }
        } else if (ca.z < 3.5) {
            // radial gradient: an ellipse whose radii are in units of the picture's height
            let aspect = max(params.masks.w, 1e-6);
            // turned back by its own clockwise angle (y is down), which rides in the kind's fraction: kind = 3 + angle / 360 * 0.49
            let v = vec2<f32>((G_POS.x - cb.x) * aspect, G_POS.y - cb.y);
            let ang = radians((ca.z - 3.0) / 0.49 * 360.0);
            let sn = sin(ang);
            let cs = cos(ang);
            let u = vec2<f32>(v.x * cs + v.y * sn, -v.x * sn + v.y * cs);
            let q = vec2<f32>(u.x / max(cb.z, 1e-6), u.y / max(cb.w, 1e-6));
            w = ease_down(1.0 - ca.w, 1.0, length(q));
        } else if (ca.z < 4.5) {
            // a stored raster: layer `ca.w`
            // (a layer past the last is nothing: a mask whose raster is not on one selects nothing)
            if (ca.w < 7.5) {
                w = raster_alpha(i32(ca.w + 0.5), G_POS);
            } else if (ca.w < 9.5) {
                // the hi tier (#861): slot `ca.w - 8`, the raster's own size in `cb.zw`
                w = raster_alpha_hi(i32(ca.w + 0.5) - 8, G_POS, cb.zw);
            }
        } else if (ca.z < 5.5) {
            // another mask (#150): the alpha of the block `ca.w`, which the host packed before this one (255: none)
            let s = u32(ca.w + 0.5);
            if (s < i) {
                w = G_ALPHA[s];
            }
        } else {
            // a polygon (#936): its points `cb.y` from the pool's `cb.x`, feather in `ca.w`
            w = polygon_weight(u32(cb.x + 0.5), u32(cb.y + 0.5), ca.w);
        }
        if (ca.y > 0.5) {
            w = 1.0 - w;
        }
        if (ca.x < 0.5) {
            a = max(a, w);
        } else if (ca.x < 1.5) {
            a = a * (1.0 - w);
        } else {
            a = a * w;
        }
    }
    if (mask_set.blocks[i].head.y > 0.5) {
        a = 1.0 - a;
    }
    return a * mask_set.blocks[i].head.x;
}

// Sum every mask's local sliders, weighted by its alpha, into G_LOCAL. The range value is the
// pixel's colour after the global white balance and Exposure, as the screen encodes it (luminance, hue,
// saturation): a range mask does not move when its own local sliders change the pixel.
fn apply_masks(raw: vec3<f32>) {
    G_LOCAL = LocalAdj(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let n = min(u32(params.masks.x), 16u);
    if (n == 0u) {
        return;
    }
    let e = clamp(raw * exp2(params.ev_contrast.x), vec3<f32>(0.0), vec3<f32>(1.0));
    let v = srgb_scalar(luma(e));
    let hs = hue_sat(vec3<f32>(srgb_scalar(e.r), srgb_scalar(e.g), srgb_scalar(e.b)));
    G_MASK_V = v;
    G_MASK_H = hs.x;
    G_MASK_S = hs.y;
    for (var i = 0u; i < n; i = i + 1u) {
        let a = mask_alpha(i, v, hs.x, hs.y);
        // only a mask that a later mask reads keeps its alpha (head.w): with no references nothing is stored
        if (mask_set.blocks[i].head.w > 0.5) {
            G_ALPHA[i] = a;
        }
        if (a > 0.0) {
            let b = mask_set.blocks[i];
            G_LOCAL.ev = G_LOCAL.ev + a * b.l1.x;
            G_LOCAL.contrast = G_LOCAL.contrast + a * b.l1.y;
            G_LOCAL.hi = G_LOCAL.hi + a * b.l1.z;
            G_LOCAL.sh = G_LOCAL.sh + a * b.l1.w;
            G_LOCAL.wh = G_LOCAL.wh + a * b.l2.x;
            G_LOCAL.bl = G_LOCAL.bl + a * b.l2.y;
            G_LOCAL.temp = G_LOCAL.temp + a * b.l2.z;
            G_LOCAL.tint = G_LOCAL.tint + a * b.l2.w;
            G_LOCAL.sat = G_LOCAL.sat + a * b.l3.x;
            G_LOCAL.vib = G_LOCAL.vib + a * b.l3.y;
            G_LOCAL.tex = G_LOCAL.tex + a * b.l3.z;
            G_LOCAL.cla = G_LOCAL.cla + a * b.l3.w;
            G_LOCAL.smooth_w = G_LOCAL.smooth_w + a * b.l4.x;
            G_LOCAL.hue = G_LOCAL.hue + a * b.l4.y;
        }
    }
}

// The handles of the shown mask's first gradient range, drawn over the photo (display only): a linear
// gradient's line with its two end lines and handles, or a radial one's ellipse with its centre and
// the ends of its radii. `uv` is the pixel's place in the picture's own space. Light with a dark edge, so
// it reads on any photo; widths come from fwidth, so they stay a few pixels at any size.
fn gradient_handles(c: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let which = overlay_which();
    if (which == 0u || which > min(u32(params.masks.x), 16u)) {
        return c;
    }
    var k = 0u;
    var found = false;
    for (var i = 0u; i < 16u; i = i + 1u) {
        if (!found && i < u32(mask_set.blocks[which - 1u].head.z) && ((mask_set.blocks[which - 1u].comps[2u * i].z > 1.5 && mask_set.blocks[which - 1u].comps[2u * i].z < 3.5) || mask_set.blocks[which - 1u].comps[2u * i].z > 5.5)) {
            k = i;
            found = true;
        }
    }
    if (!found) {
        return c;
    }
    let ca = mask_set.blocks[which - 1u].comps[2u * k];
    let cb = mask_set.blocks[which - 1u].comps[2u * k + 1u];
    let aspect = max(params.masks.w, 1e-6);
    // a square space, in units of one screen pixel
    let px = max(max(fwidth(uv.x) * aspect, fwidth(uv.y)), 1e-7);
    let p = vec2<f32>(uv.x * aspect, uv.y) / px;
    var line_d = 1e9; // distance to the drawn lines, in pixels
    var dot_d = 1e9;  // distance to the nearest handle, in pixels
    if (ca.z < 2.5) {
        let a = vec2<f32>(cb.x * aspect, cb.y) / px;
        let b = vec2<f32>(cb.z * aspect, cb.w) / px;
        let ab = b - a;
        let len2 = max(dot(ab, ab), 1e-6);
        let t = clamp(dot(p - a, ab) / len2, 0.0, 1.0);
        line_d = length(p - (a + ab * t));
        // the two lines across the gradient, through the start and the end
        let n = normalize(vec2<f32>(-ab.y, ab.x) + vec2<f32>(1e-6));
        line_d = min(line_d, min(abs(dot(p - a, n)), abs(dot(p - b, n))));
        dot_d = min(length(p - a), length(p - b));
    } else if (ca.z > 5.5) {
        // a polygon (#936): its edges and a dot at each point
        let n = u32(cb.y + 0.5);
        var pj = poly_point(u32(cb.x + 0.5) + max(n, 1u) - 1u);
        for (var i = 0u; i < n; i = i + 1u) {
            let pi = poly_point(u32(cb.x + 0.5) + i);
            let a = vec2<f32>(pj.x * aspect, pj.y) / px;
            let b = vec2<f32>(pi.x * aspect, pi.y) / px;
            let ab = b - a;
            let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
            line_d = min(line_d, length(p - (a + ab * t)));
            dot_d = min(dot_d, length(p - b));
            pj = pi;
        }
    } else {
        let ctr = vec2<f32>(cb.x * aspect, cb.y) / px;
        let r = vec2<f32>(max(cb.z, 1e-6), max(cb.w, 1e-6)) / px;
        // turned by its own clockwise angle (#936): the outline and the handles turn with it
        let ang = radians((ca.z - 3.0) / 0.49 * 360.0);
        let sn = sin(ang);
        let cs = cos(ang);
        let v = p - ctr;
        let q = vec2<f32>(v.x * cs + v.y * sn, -v.x * sn + v.y * cs) / r;
        line_d = abs(length(q) - 1.0) * min(r.x, r.y);
        let ex = vec2<f32>(cs, sn) * r.x;
        let ey = vec2<f32>(-sn, cs) * r.y;
        // the rotate handle: a dot 22 pixels past the top of the ellipse (up when the angle is 0), joined to it by a line
        let up = vec2<f32>(sn, -cs);
        let along = dot(v, up);
        if (along > r.y && along < r.y + 22.0) {
            line_d = min(line_d, abs(dot(v, vec2<f32>(cs, sn))));
        }
        let rot = ctr + up * (r.y + 22.0);
        dot_d = min(length(p - ctr), min(length(p - (ctr + ex)), min(length(p - (ctr + ey)), length(p - rot))));
    }
    if (line_d < 1.0 || dot_d < 6.0) {
        return vec3<f32>(1.0, 0.86, 0.25);
    }
    if (line_d < 2.2 || dot_d < 8.0) {
        return c * 0.25;
    }
    return c;
}

fn spot_point(i: u32) -> vec2<f32> {
    let v = mask_set.spots[129u + (i >> 1u)];
    return select(v.xy, v.zw, (i & 1u) == 1u);
}

// The Remove tool's guides (#913), drawn over the photo while its tab is open (display only, never an export): each spot's outline, a circle's ring or a
// brush stroke's two edges, light with a dark edge like the gradient handles; the selected one is yellow with a dot at its centre. A spot's size is a
// fraction of the LONG edge, a circle's a radius and a brush's the stroke's diameter. `uv` is the picture's own space.
fn spot_guides(c: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let n = min(u32(mask_set.spots[0].x + 0.5), 64u);
    if (n == 0u) {
        return c;
    }
    let sel = i32(mask_set.spots[0].y + 0.5) - 1;
    let aspect = max(params.masks.w, 1e-6);
    let px = max(max(fwidth(uv.x) * aspect, fwidth(uv.y)), 1e-7);
    let p = vec2<f32>(uv.x * aspect, uv.y) / px;
    let long = max(aspect, 1.0) / px;
    var line_d = 1e9;
    var sel_d = 1e9;
    var dot_d = 1e9;
    for (var i = 0u; i < n; i = i + 1u) {
        let a = mask_set.spots[1u + 2u * i];
        let b = mask_set.spots[2u + 2u * i];
        var d = 1e9;
        if (a.x < 0.5) {
            let ctr = vec2<f32>(a.y * aspect, a.z) / px;
            d = abs(length(p - ctr) - a.w * long);
            if (i32(i) == sel) {
                dot_d = min(dot_d, length(p - ctr));
                dot_d = min(dot_d, length(p - (ctr + vec2<f32>(a.w * long, 0.0))));
            }
        } else {
            let first = u32(a.y + 0.5);
            let cnt = max(u32(a.z + 0.5), 1u);
            var best = 1e9;
            var q = spot_point(first);
            for (var k = 0u; k < cnt; k = k + 1u) {
                let r = spot_point(first + k);
                let pa = vec2<f32>(q.x * aspect, q.y) / px;
                let pb = vec2<f32>(r.x * aspect, r.y) / px;
                let ab = pb - pa;
                let t = clamp(dot(p - pa, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
                best = min(best, length(p - (pa + ab * t)));
                q = r;
            }
            d = abs(best - 0.5 * a.w * long);
            if (i32(i) == sel) {
                let s0 = spot_point(first);
                dot_d = min(dot_d, length(p - vec2<f32>(s0.x * aspect, s0.y) / px));
            }
        }
        if (i32(i) == sel) {
            sel_d = min(sel_d, d);
        } else {
            line_d = min(line_d, d);
        }
    }
    if (sel_d < 1.2 || dot_d < 5.0) {
        return vec3<f32>(1.0, 0.86, 0.25);
    }
    if (line_d < 1.0) {
        return vec3<f32>(1.0, 1.0, 1.0);
    }
    if (sel_d < 2.6 || line_d < 2.2 || dot_d < 7.0) {
        return c * 0.25;
    }
    return c;
}

// The overlay's mask (1-based, 0 = none) and its style bits, both packed in masks.y (#855).
fn overlay_which() -> u32 {
    return u32(params.masks.y) & 255u;
}
fn overlay_style() -> u32 {
    return (u32(params.masks.y) >> 8u) & 255u;
}
// The Color Mixer band whose colour the photo shows (#1081; 1-based, 0 = none), packed above the style in masks.y.
fn overlay_band() -> u32 {
    return u32(params.masks.y) >> 16u;
}

// Matplotlib's inferno at every 8th of 256 steps (the last anchor is step 255), sRGB levels: the heat map of a mask's strength (#855).
// A table of 33 anchors rather than a texture (a texture would be one more binding in every display pipeline); linear between them
// is within 2 levels of the 256-entry table (masks.rs inferno_at is the CPU mirror a test holds it to).
var<private> INFERNO: array<vec3<f32>, 33> = array<vec3<f32>, 33>(vec3<f32>(0.0, 0.0, 4.0), vec3<f32>(4.0, 3.0, 18.0), vec3<f32>(11.0, 7.0, 36.0), vec3<f32>(21.0, 11.0, 55.0), vec3<f32>(33.0, 12.0, 74.0), vec3<f32>(47.0, 10.0, 91.0), vec3<f32>(61.0, 9.0, 101.0), vec3<f32>(74.0, 12.0, 107.0), vec3<f32>(87.0, 16.0, 110.0), vec3<f32>(100.0, 21.0, 110.0), vec3<f32>(113.0, 25.0, 110.0), vec3<f32>(125.0, 30.0, 109.0), vec3<f32>(138.0, 34.0, 106.0), vec3<f32>(151.0, 39.0, 102.0), vec3<f32>(163.0, 44.0, 97.0), vec3<f32>(176.0, 49.0, 91.0), vec3<f32>(188.0, 55.0, 84.0), vec3<f32>(199.0, 62.0, 76.0), vec3<f32>(210.0, 70.0, 68.0), vec3<f32>(219.0, 80.0, 59.0), vec3<f32>(228.0, 90.0, 49.0), vec3<f32>(235.0, 102.0, 40.0), vec3<f32>(241.0, 115.0, 29.0), vec3<f32>(246.0, 128.0, 19.0), vec3<f32>(249.0, 142.0, 9.0), vec3<f32>(251.0, 157.0, 7.0), vec3<f32>(252.0, 172.0, 17.0), vec3<f32>(251.0, 188.0, 33.0), vec3<f32>(249.0, 203.0, 53.0), vec3<f32>(245.0, 219.0, 76.0), vec3<f32>(242.0, 234.0, 105.0), vec3<f32>(243.0, 246.0, 138.0), vec3<f32>(252.0, 255.0, 164.0));

fn inferno(t: f32) -> vec3<f32> {
    let x = clamp(t, 0.0, 1.0) * 255.0;
    var i = u32(floor(x / 8.0));
    var f = (x - f32(i) * 8.0) / 8.0;
    if (x >= 248.0) {
        i = 31u;
        f = (x - 248.0) / 7.0;
    }
    return mix(INFERNO[i], INFERNO[i + 1u], f) / 255.0;
}

// The overlay mask's alpha at this pixel (0 when none is asked for): what the display draws red, or as a heat map.
fn overlay_alpha() -> f32 {
    let which = overlay_which();
    if (which == 0u || which > min(u32(params.masks.x), 16u)) {
        return 0.0;
    }
    return mask_alpha(which - 1u, G_MASK_V, G_MASK_H, G_MASK_S);
}

// The tone-mapped colour at `suv` on the working image, everything through
// colour boost -- shared by the display fragment shader and the histogram
// compute shader so the histogram can never drift from what's on screen.
// `raw` is the un-graded sample at `suv`, fetched by the caller: the display
// shader uses `textureSample` (screen-space-derivative auto-LOD, for free
// antialiasing when the image is shown minified) which is fragment-stage
// only, so it can't live in here where a compute shader also calls this.
// Smooth (#907): the luminance of the picture's creases and broad ridges flattened where a mask asked: the pixel's luminance blurred to about 5 px
// (grain stays) is pulled to the broad level of the lit mask by the field's weight, `c *= 2^-((small - large) * M)`: the colour and the falloff
// stay. The blur is read off the mip chain: a level whose texel is about 3.5 sigma wide (a box of that width is a Gaussian of that sigma).
fn smooth_flatten(c: vec3<f32>, suv: vec2<f32>) -> vec3<f32> {
    let f = textureSampleLevel(smooth_img, samp, suv, 0.0);
    if (f.g < 0.002) {
        return c;
    }
    let sigma_px = 5.0 * f32(textureDimensions(img, 0).x) / 1440.0;
    let small = log2(max(luma(textureSampleLevel(img, samp, suv, max(log2(3.46 * sigma_px), 0.0)).rgb), 1e-5));
    return c * exp2(-(small - f.r) * f.g);
}

// The clamp at black near black (#999 sha 4): where a dark pixel has a channel below black, keep its luminance and take the colour out
// (blend toward grey just enough that every channel is >= 0; none at all when its luminance is <= 0), ramped off by luminance 0.01..0.03.
fn clamp_near_black(c: vec3<f32>) -> vec3<f32> {
    let per = max(c, vec3<f32>(0.0));
    if (min(c.r, min(c.g, c.b)) >= 0.0) {
        return c;
    }
    let l = luma(c);
    var k = vec3<f32>(0.0);
    if (l > 0.0) {
        let tn = select(vec3<f32>(0.0), -c / (vec3<f32>(l) - c), c < vec3<f32>(0.0));
        k = mix(c, vec3<f32>(l), max(tn.x, max(tn.y, tn.z)));
    }
    return mix(per, k, 1.0 - smoothstep(0.01, 0.03, l));
}

fn graded_color(raw_signed: vec3<f32>, suv: vec2<f32>) -> vec3<f32> {
    // The ONE clamp at black (#999). The working image carries what is below black (sensor noise, signed) so averages keep their mean; every
    // nonlinear stage from here on sees light >= 0, as before. Camera white balance is already in the pixel.
    let raw = clamp_near_black(raw_signed);
    var c = raw;
    let raw_luma = luma(raw);

    // The masks' local sliders (#147), weighted by each mask's alpha at this pixel, are added to
    // the global ones below: one per-pixel stage, so the histogram and every export tile agree.
    // The range masks read the pixel as the user sees it before any local change: after the GLOBAL
    // white balance and Exposure, so a hue picked off the screen lands where it was picked. A mask's own
    // Temp and Tint never move what it selects.
    apply_masks(white_balance(raw, params.orient_wb_sat.y, params.orient_wb_sat.z));

    c = white_balance(c, params.orient_wb_sat.y + G_LOCAL.temp, params.orient_wb_sat.z + G_LOCAL.tint);
    c = c * exp2(params.ev_contrast.x + G_LOCAL.ev);
    c = smooth_flatten(c, suv);
    // The local base (#650): how bright this pixel's surroundings are, in proportion to the pixel.
    G_RATIO = 1.0;
    let base_log = textureSampleLevel(base_img, samp, suv, 0.0).r;
    if (base_log > -100.0) {
        G_RATIO = clamp(exp2(base_log) / max(raw_luma, 1e-4), 0.125, 8.0);
    }
    c = tone(c, params.vib_tone.y + G_LOCAL.hi, params.vib_tone.z + G_LOCAL.sh, params.vib_tone.w + G_LOCAL.wh, params.blacks_curve.x + G_LOCAL.bl);

    // Contrast pivots on middle grey so it does not shift overall brightness.
    // (A raw's Contrast is Lightroom's measured effect after its look: `lr_lift` in display_encode, #543.)
    let raw_look = ((i32(params.geom.w) >> 5) & 1) == 1;
    let k = contrast_exponent(select(params.ev_contrast.y + G_LOCAL.contrast, 0.0, raw_look));
    let pivot = vec3<f32>(0.18);
    c = max(c, vec3<f32>(1e-6));
    c = pivot * pow(c / pivot, vec3<f32>(k));

    // The four curve rows weigh a pixel by its DISPLAYED tone. For a raw that is after the default look, so they act in `display_encode` (#489): laid
    // on scene-linear luma, where a raw's brightest sky is 0.3 to 0.5, Curve Highlights (the band from 0.6) and Curve Lights did nothing at all.
    if (!raw_look) {
        c = parametric_curve(
            c,
            params.blacks_curve.y,
            params.blacks_curve.z,
            params.blacks_curve.w,
            params.curve_vig.x,
        );
    }
    c = texture_clarity(c, raw_luma, suv, params.tex_clarity_dehaze.x + G_LOCAL.tex, params.tex_clarity_dehaze.y + G_LOCAL.cla);
    c = dehaze(c, raw_luma, suv, params.tex_clarity_dehaze.z);
    c = dehaze_adaptive(c, raw, suv, params.tex_clarity_dehaze.w);
    // (A raw's Saturation and Vibrance are Lightroom's measured effect after its look: `lr_colour` in display_encode, #543.)
    c = color_boost(c, select(params.orient_wb_sat.w + G_LOCAL.sat, 0.0, raw_look), select(params.vib_tone.x + G_LOCAL.vib, 0.0, raw_look));
    // (A raw's HSL and colour grading run in `display_encode`, after its look, next to its Saturation and Vibrance.)
    if (!raw_look) {
        c = hue_rotate(c, G_LOCAL.hue);
        G_HSL_IN = c;
        c = hsl_grade(c);
    }
    return max(c, vec3<f32>(0.0));
}

// ---- The default look for a raw (crates/pipeline/src/base_tone.rs) ----------
// Lightroom's default rendering, measured: scene-linear luminance to
// display-linear, 64 points evenly spaced in stops from 2^-12 to 2^2. Applied
// in linear ProPhoto with the hue kept, after every edit, before the sRGB
// encode, and only for a raw (geom.w bit 5). A test pins this table to the
// Rust copy.
var<private> BASE_TONE: array<f32, 64> = array<f32, 64>(
    0.000214, 0.000249, 0.000291, 0.000340, 0.000396, 0.000462, 0.000539, 0.000629,
    0.000733, 0.000856, 0.000998, 0.001164, 0.001358, 0.001584, 0.001848, 0.002156,
    0.002515, 0.002933, 0.003422, 0.003861, 0.004484, 0.005304, 0.006372, 0.007762,
    0.009512, 0.011702, 0.014433, 0.017840, 0.022138, 0.027537, 0.034285, 0.042662,
    0.053073, 0.065994, 0.081802, 0.101080, 0.124627, 0.153431, 0.188982, 0.232158,
    0.282568, 0.339440, 0.401598, 0.466713, 0.531595, 0.594311, 0.653865, 0.709232,
    0.759152, 0.802658, 0.840231, 0.872486, 0.899426, 0.920540, 0.935744, 0.946159,
    0.953477, 0.959609, 0.968923, 0.983676, 0.996069, 1.000000, 1.000000, 1.000000,
);

fn base_tone(x: f32) -> f32 {
    if (x <= 0.0) {
        return 0.0;
    }
    let f = (log2(x) + 12.0) * (63.0 / 14.0);
    if (f <= 0.0) {
        return x * BASE_TONE[0] * 4096.0;
    }
    if (f >= 63.0) {
        return 1.0;
    }
    let i = u32(floor(f));
    let t = f - floor(f);
    return mix(BASE_TONE[i], BASE_TONE[i + 1u], t);
}

// The DNG SDK's RefBaselineRGBTone: the largest and smallest channels go
// through the curve, and the middle one keeps its place between them.
fn rgb_tone(c: vec3<f32>) -> vec3<f32> {
    let hi = max(c.r, max(c.g, c.b));
    let lo = min(c.r, min(c.g, c.b));
    let hh = base_tone(hi);
    let ll = base_tone(lo);
    if (hi <= lo) {
        return vec3<f32>(hh);
    }
    return ll + (hh - ll) * (c - vec3<f32>(lo)) / (hi - lo);
}

const SRGB_TO_PROPHOTO = mat3x3<f32>(
    vec3<f32>(0.5293, 0.0984, 0.0169),
    vec3<f32>(0.3300, 0.8734, 0.1177),
    vec3<f32>(0.1407, 0.0282, 0.8654),
);
const PROPHOTO_TO_SRGB = mat3x3<f32>(
    vec3<f32>(2.0342, -0.2288, -0.0086),
    vec3<f32>(-0.7276, 1.2317, -0.1533),
    vec3<f32>(-0.3066, -0.0029, 1.1619),
);

fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = 12.92 * v;
    let hi = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, v <= vec3<f32>(0.0031308));
}

// Linear edited colour to what the screen shows: the default look for a raw,
// then sRGB. A JPEG (decoded with the sRGB curve) round-trips exactly.
fn display_encode(c: vec3<f32>) -> vec3<f32> {
    var col = max(c, vec3<f32>(0.0));
    if (((i32(params.geom.w) >> 5) & 1) == 1) {
        let pp = max(SRGB_TO_PROPHOTO * col, vec3<f32>(0.0));
        col = PROPHOTO_TO_SRGB * rgb_tone(pp);
        // The five Light sliders, Lightroom's measured effect, as one neutral lift by the pixel's display tone (#543).
        let yb = srgb_scalar(clamp(luma(col), 0.0, 1.0));
        let lift = lr_effect(LR_ROW_BLACKS, params.blacks_curve.x + G_LOCAL.bl, yb)
            + lr_effect(LR_ROW_SHADOWS, params.vib_tone.z + G_LOCAL.sh, yb)
            + lr_effect(LR_ROW_HIGHLIGHTS, params.vib_tone.y + G_LOCAL.hi, yb)
            + lr_effect(LR_ROW_WHITES, params.vib_tone.w + G_LOCAL.wh, yb)
            + lr_effect(LR_ROW_CONTRAST, params.ev_contrast.y + G_LOCAL.contrast, yb);
        col = lr_lift(col, lift);
        col = lr_colour(col, params.vib_tone.x + G_LOCAL.vib, params.orient_wb_sat.w + G_LOCAL.sat);
        col = hue_rotate(col, G_LOCAL.hue);
        G_HSL_IN = col;
        col = hsl_grade(col);
        // The parametric curve, on the tone the pixel now has (a JPEG's runs in `graded_color`, where its tone already is the displayed one) (#489)
        col = parametric_curve(col, params.blacks_curve.y, params.blacks_curve.z, params.blacks_curve.w, params.curve_vig.x);
    }
    return srgb_encode(col);
}
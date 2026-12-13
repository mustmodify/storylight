// Noise reduction for the full-resolution window: a compute pass over one
// pixel per photosite (Rust's `Detail`), written to a second texture that the
// display shader reads in place of the raw window. Sharpening and Masking then
// sample the same denoised pixels for the centre and for every neighbour, so
// sharpening crisps the picture, not the grain this removed. Rebuilt only when
// a noise slider or the window changes, never per frame.
//
// Lightroom's two sliders:
//
// Luminance: a bilateral filter on brightness over 5×5 neighbours one
// photosite apart, weighted by how close their brightness is in square-root
// terms. These are the sensor's own values, before Exposure, and a sensor's
// grain (shot noise) grows with the square root of the light, so in that
// space grain is about the same size at every level: shadows and highlights
// are smoothed alike relative to their grain, specks at black included, and
// an edge many grain widths high keeps its weight near zero and stays sharp.
//
// Color: each neighbour's colour (rgb over brightness, so brightness is left
// alone) averaged over 5×5 neighbours spread several photosites apart (colour
// noise comes in blotches wider than a photosite), weighted by brightness and
// colour similarity, so a colour doesn't bleed across an edge — whether the
// two sides differ in brightness or only in colour.

struct DenoiseParams {
    // x: luminance (0..1), y: how much of the averaged colour replaces the
    // pixel's own (0..1), z and w: the weights of two wider rings of colour
    // taps, 3 and 5 photosites apart, beside the dense one. Rust maps the
    // Color slider onto y, z and w, continuously (`DenoisePass::shape`).
    amounts: vec4<f32>,
    // xy: the image's size in texels
    dims: vec4<u32>,
    // x: photosites per texel — 1 for the full-resolution window or a
    // JPEG/TIFF/PNG, 2 for a raw's half-resolution working image, whose texels
    // each average a 2×2 quad (so they carry about half the grain). Reach and
    // grain are set in photosites, so the result matches across the switch.
    site: vec4<f32>,
    // The photo's noise (noise.rs): the spread of sqrt(brightness + FLOOR) per
    // photosite in eight brightness bands, dark to light (spread0: bands 0-3,
    // spread1: bands 4-7). One table per photo, the same for fit view, the
    // window and the export.
    spread0: vec4<f32>,
    spread1: vec4<f32>,
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var<uniform> np: DenoiseParams;

const REC709 = vec3<f32>(0.2126, 0.7152, 0.0722);

// The sensor's noise floor, in linear brightness (white = 1): roughly where
// read noise swamps the signal. Brightness is compared as sqrt(l + FLOOR), so
// specks at or below black still look like the dark surface around them.
const FLOOR = 0.002;

// The tolerance for "the same surface", in sqrt(brightness), is a multiple of
// the photo's own measured noise spread (noise.rs), so a frame whose shadows
// carry four times the noise gets four times the tolerance (JW's _T1A7296,
// ISO 10000, where the old fixed tolerance, 0.03, read the noise as edges).
//
// Luminance: the multiple is one curve of the slider, fitted to JW's Lightroom
// exports on four photos (docs/design/noise-reduction-high-iso.md): Luminance
// 30 is 1.8 spreads, 60 is 3, 90 is 5, 100 is 6; knots below, straight lines
// between them.
const LUM_KNOTS = array<vec2<f32>, 5>(
    vec2<f32>(0.0, 0.0), vec2<f32>(0.3, 1.8), vec2<f32>(0.6, 3.0), vec2<f32>(0.9, 5.0), vec2<f32>(1.0, 6.0));

fn lum_multiple(a: f32) -> f32 {
    for (var i = 1; i < 5; i = i + 1) {
        if (a <= LUM_KNOTS[i].x) {
            let t = (a - LUM_KNOTS[i - 1].x) / (LUM_KNOTS[i].x - LUM_KNOTS[i - 1].x);
            return mix(LUM_KNOTS[i - 1].y, LUM_KNOTS[i].y, t);
        }
    }
    return LUM_KNOTS[4].y;
}

// Colour: three spreads, and never less than an ordinary frame's (0.01): a clean
// frame's colour speckle stays where it was calibrated.
const GRAIN_SPREADS = 3.0;
const BASE_SPREAD = 0.01;

// The centres of the eight brightness bands of noise.rs, in sqrt(brightness +
// FLOOR), and the photo's spread at brightness `s` between them. Per photosite.
const BAND_AT = array<f32, 8>(0.07, 0.125, 0.185, 0.27, 0.385, 0.535, 0.72, 0.91);

fn band_spread(b: i32) -> f32 {
    let i = clamp(b, 0, 7);
    if (i < 4) {
        return np.spread0[i];
    }
    return np.spread1[i - 4];
}

fn spread_at(s: f32) -> f32 {
    if (s <= BAND_AT[0]) {
        return band_spread(0);
    }
    for (var b = 1; b < 8; b = b + 1) {
        if (s <= BAND_AT[b]) {
            let t = (s - BAND_AT[b - 1]) / (BAND_AT[b] - BAND_AT[b - 1]);
            return mix(band_spread(b - 1), band_spread(b), t);
        }
    }
    return band_spread(7);
}

// How much more noise the photo has in its darkest bands than an ordinary frame: 0 for a clean frame (the colour filter is
// exactly as calibrated), up to 1 for one like JW's _T1A7296 (ISO 10000, shadows at about twice the ordinary spread and more).
// Its colour filter then accepts neighbours of a much wider range of colours as "the same surface" (5 times the tolerance at 1):
// wider RINGS (9 and 17 photosites, 100 taps) did not help at all (colour speckle .0182 -> .0189 on _T1A7296) and cost nothing
// measurable; the tolerance did (.0182 -> .0080).
fn chroma_gate() -> f32 {
    let dark = (np.spread0.x + np.spread0.y + np.spread0.z) / 3.0;
    return clamp((dark - 0.008) / 0.012, 0.0, 1.0);
}

// The colour filter's tolerance for the brightness of "the same surface" at
// brightness `s`, in this texture's texels (a texel holding `site` photosites
// carries 1/site of a photosite's noise).
fn grain_at(s: f32) -> f32 {
    return GRAIN_SPREADS * max(spread_at(s), BASE_SPREAD) / np.site.x;
}

fn at(p: vec2<i32>) -> vec3<f32> {
    let q = clamp(p, vec2<i32>(0), vec2<i32>(np.dims.xy) - vec2<i32>(1));
    return textureLoad(src, q, 0).rgb;
}

fn lum(c: vec3<f32>) -> f32 {
    return dot(c, REC709);
}

fn root(l: f32) -> f32 {
    // Below black (#999) the root carries on as its own tangent at 0, so two pixels below black are still told apart by the weights: with
    // them all at sqrt(FLOOR) the neighbours at or below black always got full weight and the positive ones less, a bias to the low side.
    // Exactly the old value for l >= 0.
    return select(sqrt(FLOOR) + l / (2.0 * sqrt(FLOOR)), sqrt(l + FLOOR), l >= 0.0);
}

// Colour as a ratio to brightness, offset by the floor so it stays finite at
// black. lum(chroma(c)) is 1, so scaling it by a brightness gives back that
// brightness exactly.
fn chroma(c: vec3<f32>) -> vec3<f32> {
    // Signed (#999): the working image carries what sensor noise puts below black, so the averages keep their mean. For c >= 0 this is exactly
    // what it was. The divisor is kept above FLOOR / 4 so a pixel whose brightness is deep below black cannot blow its ratio up.
    return (c + vec3<f32>(FLOOR)) / max(lum(c) + FLOOR, FLOOR * 0.25);
}

// The colour of the 5×5 neighbours about `apart` photosites apart around `p`
// (in texels, at least one), weighted by distance and by how alike they are:
// within about twice the grain in brightness and a colour ratio about 0.5
// apart is still the same surface; speckle sits inside that, a red/green edge
// far outside it.
fn colour_average(p: vec2<i32>, ch: vec3<f32>, sc: f32, apart: f32) -> vec3<f32> {
    // A colour ratio is brightness over brightness: its noise is the brightness
    // noise over the brightness itself (2 * spread / s in sqrt terms, per channel,
    // and a difference of two neighbours' ratios has more than that), which in
    // the shadows of a noisy frame is far more than the 0.5 that is enough in
    // the lights. Five of those, never less than 0.5.
    let tol = max(0.5, 10.0 * max(spread_at(sc), BASE_SPREAD) / (np.site.x * sc)) * (1.0 + 4.0 * chroma_gate());
    let site = np.site.x;
    let step = max(i32(round(apart / site)), 1);
    let grain = 2.0 * grain_at(sc);
    var csum = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var j = -2; j <= 2; j = j + 1) {
        for (var i = -2; i <= 2; i = i + 1) {
            let o = vec2<f32>(f32(i), f32(j));
            let s = at(p + vec2<i32>(i, j) * step);
            let d = root(lum(s)) - sc;
            let cs = chroma(s);
            let dc = cs - ch;
            let w = exp(-dot(o, o) / 8.0 - d * d / (2.0 * grain * grain) - dot(dc, dc) / (2.0 * tol * tol));
            csum = csum + w * cs;
            wsum = wsum + w;
        }
    }
    return csum / wsum;
}

@compute @workgroup_size(16, 16, 1)
fn denoise_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= np.dims.x || gid.y >= np.dims.y) {
        return;
    }
    let p = vec2<i32>(gid.xy);
    let c = at(p);
    let lc = lum(c);
    let sc = root(lc);

    var l_out = lc;
    let lum_amt = np.amounts.x;
    if (lum_amt > 0.0) {
        // In photosites: a texel holding `site` of them is that much farther
        // away, and carries 1/site of a photosite's grain.
        let site = np.site.x;
        let sigma = max(lum_multiple(lum_amt) * spread_at(sc) / site, 1e-5);
        var sum = 0.0;
        var wsum = 0.0;
        for (var j = -2; j <= 2; j = j + 1) {
            for (var i = -2; i <= 2; i = i + 1) {
                // The same weights in TEXELS whatever the view: a fit-view texel already averages `site` x `site`
                // photosites, so its noise is smaller but independent of its neighbours', and the same taps then
                // leave the same share of it as in the 100 % window (measured: weighting by photosite distance left
                // 0.47 of the grain in fit view against 0.29 in the window).
                let o = vec2<f32>(f32(i), f32(j));
                let l = lum(at(p + vec2<i32>(i, j)));
                let d = root(l) - sc;
                let w = exp(-dot(o, o) / 4.5 - d * d / (2.0 * sigma * sigma));
                sum = sum + w * l;
                wsum = wsum + w;
            }
        }
        l_out = sum / wsum;
    }

    var ch = chroma(c);
    let col_amt = np.amounts.y;
    if (col_amt > 0.0) {
        // Neighbours one photosite apart always, for fine speckle; past
        // Lightroom's 25, rings 3 and then 5 photosites apart fade in, for
        // wider blotches. Odd spacings: every second photosite lines up with
        // the Bayer pattern.
        let w3 = np.amounts.z;
        let w5 = np.amounts.w;
        var avg = colour_average(p, ch, sc, 1.0);
        if (w3 > 0.0) {
            avg = avg + w3 * colour_average(p, ch, sc, 3.0);
        }
        if (w5 > 0.0) {
            avg = avg + w5 * colour_average(p, ch, sc, 5.0);
        }
        ch = mix(ch, avg / (1.0 + w3 + w5), col_amt);
    }

    // Brightness l_out may be below black too (#999). Where it is not far below, the colour ratio scales it as before (and the result's
    // brightness is exactly l_out); deep below, the pixel keeps its own values shifted by the brightness change.
    let scale = l_out + FLOOR;
    let out = select(c + vec3<f32>(l_out - lc), ch * scale - vec3<f32>(FLOOR), scale >= FLOOR * 0.25);
    textureStore(dst, p, vec4<f32>(out, 1.0));
}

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
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var<uniform> np: DenoiseParams;

const REC709 = vec3<f32>(0.2126, 0.7152, 0.0722);

// The sensor's noise floor, in linear brightness (white = 1): roughly where
// read noise swamps the signal. Brightness is compared as sqrt(l + FLOOR), so
// specks at or below black still look like the dark surface around them.
const FLOOR = 0.002;

// How far apart, in sqrt(brightness), two photosites can be and still count as
// the same surface at full strength: about three times the grain of an R5 at
// ISO 800 (sqrt-space grain ≈ 0.5 / sqrt(electrons at white)), so full
// strength still holds at ISO 3200.
const GRAIN = 0.03;

// EXPERIMENT (#78): a multiplier on GRAIN, from the uniform; 0 means 1.
fn grain_scale() -> f32 {
    return select(1.0, np.site.y, np.site.y > 0.0);
}

fn at(p: vec2<i32>) -> vec3<f32> {
    let q = clamp(p, vec2<i32>(0), vec2<i32>(np.dims.xy) - vec2<i32>(1));
    return textureLoad(src, q, 0).rgb;
}

fn lum(c: vec3<f32>) -> f32 {
    return dot(c, REC709);
}

fn root(l: f32) -> f32 {
    return sqrt(max(l, 0.0) + FLOOR);
}

// Colour as a ratio to brightness, offset by the floor so it stays finite at
// black. lum(chroma(c)) is 1, so scaling it by a brightness gives back that
// brightness exactly.
fn chroma(c: vec3<f32>) -> vec3<f32> {
    return (max(c, vec3<f32>(0.0)) + vec3<f32>(FLOOR)) / (max(lum(c), 0.0) + FLOOR);
}

// The colour of the 5×5 neighbours about `apart` photosites apart around `p`
// (in texels, at least one), weighted by distance and by how alike they are:
// within about twice the grain in brightness and a colour ratio about 0.5
// apart is still the same surface; speckle sits inside that, a red/green edge
// far outside it.
fn colour_average(p: vec2<i32>, ch: vec3<f32>, sc: f32, apart: f32) -> vec3<f32> {
    let tol = 0.5;
    let site = np.site.x;
    let step = max(i32(round(apart / site)), 1);
    let grain = 2.0 * GRAIN * grain_scale() / site;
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
        let sigma = lum_amt * GRAIN * grain_scale() / site;
        var sum = 0.0;
        var wsum = 0.0;
        for (var j = -2; j <= 2; j = j + 1) {
            for (var i = -2; i <= 2; i = i + 1) {
                let o = vec2<f32>(f32(i), f32(j)) * site;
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

    let out = ch * (max(l_out, 0.0) + FLOOR) - vec3<f32>(FLOOR);
    textureStore(dst, p, vec4<f32>(out, 1.0));
}

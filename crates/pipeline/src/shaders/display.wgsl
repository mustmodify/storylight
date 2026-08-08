// Storylight display shader.
//
// Scene-referred linear in, display-encoded out. Order mirrors how a
// photographer thinks: neutralise, expose, shape tone, shape colour, then the
// optical effects that pretend to happen in the lens.
//
// Everything here is per-pixel. Texture / Clarity / Dehaze / sharpening / noise
// reduction are deliberately absent -- they need neighbouring pixels, so they
// need their own blur passes rather than a line in this shader.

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
    // x: vignette roundness, y: grain amount, z: grain size, w: unused
    vig_grain: vec4<f32>,
};

@group(0) @binding(0) var img: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> params: Params;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    var out: VsOut;
    let x = f32(i32(vi & 1u) * 4 - 1);
    let y = f32(i32(vi >> 1u) * 4 - 1);
    out.pos = vec4<f32>(x, -y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (y + 1.0) * 0.5);
    return out;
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
fn tone(c: vec3<f32>, highlights: f32, shadows: f32, whites: f32, blacks: f32) -> vec3<f32> {
    var col = c;
    let l = luma(col);

    let hw = smoothstep(0.35, 1.0, l);
    let sw = 1.0 - smoothstep(0.0, 0.55, l);
    col = col * exp2(highlights * hw * 1.2);
    col = col * exp2(shadows * sw * 1.2);

    let ww = smoothstep(0.5, 1.0, luma(col));
    col = col * (1.0 + whites * 0.6 * ww);
    let bw = 1.0 - smoothstep(0.0, 0.35, luma(col));
    col = col + vec3<f32>(blacks * 0.12 * bw);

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

// Corner shading. Roundness moves between a boxy falloff and a circular one;
// feather softens the edge; midpoint sets where it starts.
fn vignette(c: vec3<f32>, uv: vec2<f32>, amount: f32, midpoint: f32, feather: f32, roundness: f32) -> vec3<f32> {
    if (abs(amount) < 0.001) {
        return c;
    }
    let p = (uv - vec2<f32>(0.5)) * 2.0;
    let n = mix(4.0, 2.0, clamp(roundness * 0.5 + 0.5, 0.0, 1.0));
    let d = pow(pow(abs(p.x), n) + pow(abs(p.y), n), 1.0 / n);
    let start = mix(0.2, 1.4, clamp(midpoint, 0.0, 1.0));
    let soft = max(feather, 0.01) * 0.9;
    let v = smoothstep(start - soft, start + soft, d);
    return c * (1.0 + amount * v);
}

fn hash21(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453123);
}

// Film-like grain: strongest in the midtones, coarsened by size.
fn grain(c: vec3<f32>, frag: vec2<f32>, amount: f32, size: f32) -> vec3<f32> {
    if (amount < 0.001) {
        return c;
    }
    let scale = max(size, 0.05) * 3.0;
    let n = hash21(floor(frag / scale)) - 0.5;
    let l = luma(c);
    let weight = 4.0 * l * (1.0 - l);
    return max(c + n * amount * 0.25 * weight, vec3<f32>(0.0));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let scale = params.ev_contrast.zw;
    let uv = (in.uv - vec2<f32>(0.5)) / scale + vec2<f32>(0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4<f32>(0.055, 0.055, 0.062, 1.0);
    }

    // Orientation applied here, so rotated images cost nothing to display.
    let o = i32(params.orient_wb_sat.x);
    var suv = uv;
    // Full EXIF orientation set (1..8).
    if (o == 2) { suv = vec2<f32>(1.0 - uv.x, uv.y); }          // flip H
    else if (o == 3) { suv = vec2<f32>(1.0 - uv.x, 1.0 - uv.y); } // 180
    else if (o == 4) { suv = vec2<f32>(uv.x, 1.0 - uv.y); }     // flip V
    else if (o == 5) { suv = vec2<f32>(uv.y, uv.x); }           // transpose
    else if (o == 6) { suv = vec2<f32>(uv.y, 1.0 - uv.x); }     // 90 CW
    else if (o == 7) { suv = vec2<f32>(1.0 - uv.y, 1.0 - uv.x); } // transverse
    else if (o == 8) { suv = vec2<f32>(1.0 - uv.y, uv.x); }     // 270 CW

    var c = textureSample(img, samp, suv).rgb;

    c = white_balance(c, params.orient_wb_sat.y, params.orient_wb_sat.z);
    c = c * exp2(params.ev_contrast.x);
    c = tone(c, params.vib_tone.y, params.vib_tone.z, params.vib_tone.w, params.blacks_curve.x);

    // Contrast pivots on middle grey so it does not shift overall brightness.
    let k = 1.0 + params.ev_contrast.y;
    let pivot = vec3<f32>(0.18);
    c = max(c, vec3<f32>(1e-6));
    c = pivot * pow(c / pivot, vec3<f32>(k));

    c = parametric_curve(
        c,
        params.blacks_curve.y,
        params.blacks_curve.z,
        params.blacks_curve.w,
        params.curve_vig.x,
    );
    c = color_boost(c, params.orient_wb_sat.w, params.vib_tone.x);
    c = vignette(c, uv, params.curve_vig.y, params.curve_vig.z, params.curve_vig.w, params.vig_grain.x);
    c = grain(c, in.pos.xy, params.vig_grain.y, params.vig_grain.z);

    c = pow(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
    return vec4<f32>(c, 1.0);
}

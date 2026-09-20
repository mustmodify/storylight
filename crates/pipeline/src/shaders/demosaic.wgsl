// Bayer demosaic, two entry points sharing one colour chain (`develop`):
//
// - `demosaic_half_cs`, the whole image at half resolution: each 2×2 sensor
//   quad becomes one linear sRGB pixel (R, mean of the two Gs, B). Mirrors
//   `demosaic_half` in lib.rs.
// - `demosaic_full_cs`, a window of the sensor at full resolution, one output
//   pixel per photosite, interpolated with Malvar-He-Cutler (5×5 linear
//   kernels). Used for the part of the photo a zoomed-in pane shows. Mirrors
//   `demosaic_window` in lib.rs's tests.
//
// Both are black-level subtracted, white-balanced and put through the camera's
// colour profile; the parity tests at the bottom of lib.rs enforce the mirrors.
//
// Two profile paths. Without a look (rawler's own camera matrix) it is one
// matrix multiply. With one (an Adobe .dcp) it is Adobe's full chain: matrix to
// the reference space, hue/sat map, tone curve, look table, out to sRGB. The
// second is not optional polish — Adobe's forward matrix is deliberately
// conservative and the tables carry the saturation, so a DCP rendered without
// them is flatter than no profile at all.

struct DemosaicParams {
    wb: vec4<f32>,          // premultiplied gains (wr, 1.0, wb, 0); normalized on CPU
    // x = black level, y = 1.0 / range, z = 1.0 when the mosaic holds half floats
    // (a float raw such as an HDR merge: each 16-bit texel is an f16 bit pattern
    // read back with `unpack2x16float`), 0.0 for the usual integer samples.
    black_range: vec4<f32>,
    cfa_dims: vec4<u32>,    // x = r_off packed (x | y<<1), y = b_off packed, z = half_w, w = half_h
    // Camera RGB -> linear sRGB, one row per 16-byte slot (w unused). Identity
    // when the camera has no known profile. Applied AFTER white balance, which
    // is why a neutral (1,1,1) must survive it unchanged — see color.rs.
    cam_to_srgb0: vec4<f32>,
    cam_to_srgb1: vec4<f32>,
    cam_to_srgb2: vec4<f32>,
    // The look path. Camera RGB straight to the reference space, and back out.
    cam_to_pp0: vec4<f32>,
    cam_to_pp1: vec4<f32>,
    cam_to_pp2: vec4<f32>,
    pp_to_srgb0: vec4<f32>,
    pp_to_srgb1: vec4<f32>,
    pp_to_srgb2: vec4<f32>,
    // xyz = grid dimensions (hue, saturation, value), w = offset into `look`
    // in f32 units. A zero dimension means "table absent".
    hsm_dims: vec4<u32>,
    look_dims: vec4<u32>,
    // x = tone-curve point count, y = its offset, z = 1 when a look is present.
    curve: vec4<u32>,
    // demosaic_full_cs only: the sensor window to develop, origin + size in
    // photosites.
    window: vec4<u32>,
};

@group(0) @binding(0) var bayer: texture_2d<u32>;
@group(0) @binding(1) var out_img: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var<uniform> dp: DemosaicParams;
// Hue/sat map, look table and tone curve, packed end to end. Read with manual
// trilinear rather than a sampler: hardware filter weights carry only a few
// fractional bits, so a sampler would approximate what the CPU path computes
// exactly, and the parity test would have to be loosened to hide it.
@group(0) @binding(3) var<storage, read> look: array<f32>;

// One mosaic sample as a number: the integer, or the half float it holds.
fn sample_value(v: u32) -> f32 {
    return select(f32(v), unpack2x16float(v).x, dp.black_range.z > 0.5);
}

fn norm_at(base: vec2<u32>, off: vec2<u32>) -> f32 {
    let v = textureLoad(bayer, vec2<i32>(base + off), 0).x;
    return max((sample_value(v) - dp.black_range.x) * dp.black_range.y, 0.0);
}

fn mul3(r0: vec4<f32>, r1: vec4<f32>, r2: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(r0.xyz, v), dot(r1.xyz, v), dot(r2.xyz, v));
}

// Hue in [0,6), saturation and value in [0,1] — the DNG SDK's convention, with
// value as the largest channel.
fn rgb_to_hsv(rgb: vec3<f32>) -> vec3<f32> {
    let mx = max(rgb.r, max(rgb.g, rgb.b));
    let mn = min(rgb.r, min(rgb.g, rgb.b));
    let range = mx - mn;
    if (range <= 0.0 || mx <= 0.0) {
        return vec3<f32>(0.0, 0.0, max(mx, 0.0));
    }
    var h: f32;
    if (mx == rgb.r) {
        h = (rgb.g - rgb.b) / range;
    } else if (mx == rgb.g) {
        h = (rgb.b - rgb.r) / range + 2.0;
    } else {
        h = (rgb.r - rgb.g) / range + 4.0;
    }
    return vec3<f32>(h - 6.0 * floor(h / 6.0), range / mx, mx);
}

fn hsv_to_rgb(hsv: vec3<f32>) -> vec3<f32> {
    let s = hsv.y;
    let v = hsv.z;
    if (s <= 0.0) {
        return vec3<f32>(v, v, v);
    }
    let i = floor(hsv.x);
    let f = hsv.x - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    let k = i32(i) % 6;
    if (k == 0) { return vec3<f32>(v, t, p); }
    if (k == 1) { return vec3<f32>(q, v, p); }
    if (k == 2) { return vec3<f32>(p, v, t); }
    if (k == 3) { return vec3<f32>(p, q, v); }
    if (k == 4) { return vec3<f32>(t, p, v); }
    return vec3<f32>(v, p, q);
}

fn entry(base: u32, dims: vec4<u32>, h: u32, s: u32, v: u32) -> vec3<f32> {
    let i = base + ((v * dims.x + h) * dims.y + s) * 3u;
    return vec3<f32>(look[i], look[i + 1u], look[i + 2u]);
}

// Trilinear over the grid: hue wraps, saturation and value clamp. The hue
// SHIFT is interpolated linearly, deliberately — adjacent entries can sit 180
// degrees apart, and taking the shortest arc (the obvious-looking choice)
// diverges from Lightroom exactly where it would be seen.
fn sample_table(dims: vec4<u32>, hsv: vec3<f32>) -> vec3<f32> {
    let hd = dims.x;
    let sd = dims.y;
    let vd = dims.z;
    let base = dims.w;

    let hf = (hsv.x / 6.0 - floor(hsv.x / 6.0)) * f32(hd);
    let h0 = u32(floor(hf)) % hd;
    let h1 = (h0 + 1u) % hd;
    let ht = hf - floor(hf);

    let sf = clamp(hsv.y, 0.0, 1.0) * f32(sd - 1u);
    let s0 = min(u32(floor(sf)), sd - 1u);
    let s1 = min(s0 + 1u, sd - 1u);
    let st = sf - floor(sf);

    var v0 = 0u;
    var v1 = 0u;
    var vt = 0.0;
    if (vd > 1u) {
        let vf = clamp(hsv.z, 0.0, 1.0) * f32(vd - 1u);
        v0 = min(u32(floor(vf)), vd - 1u);
        v1 = min(v0 + 1u, vd - 1u);
        vt = vf - floor(vf);
    }

    let a = mix(
        mix(entry(base, dims, h0, s0, v0), entry(base, dims, h1, s0, v0), ht),
        mix(entry(base, dims, h0, s1, v0), entry(base, dims, h1, s1, v0), ht),
        st);
    if (vd <= 1u) {
        return a;
    }
    let b = mix(
        mix(entry(base, dims, h0, s0, v1), entry(base, dims, h1, s0, v1), ht),
        mix(entry(base, dims, h0, s1, v1), entry(base, dims, h1, s1, v1), ht),
        st);
    return mix(a, b, vt);
}

fn apply_table(dims: vec4<u32>, rgb: vec3<f32>) -> vec3<f32> {
    if (dims.x == 0u || dims.y == 0u || dims.z == 0u) {
        return rgb;
    }
    let hsv = rgb_to_hsv(rgb);
    // A neutral has no hue to shift and no saturation to scale, and every real
    // profile has a value scale of exactly 1 at zero saturation.
    if (hsv.y <= 0.0) {
        return rgb;
    }
    let e = sample_table(dims, hsv);
    var h = hsv.x + e.x / 60.0;
    h = h - 6.0 * floor(h / 6.0);
    return hsv_to_rgb(vec3<f32>(h, clamp(hsv.y * e.y, 0.0, 1.0), max(hsv.z * e.z, 0.0)));
}

// Piecewise-linear along the profile's tone curve. Values past the last point
// pass through rather than clamping — highlight headroom is real, and the
// display stage clamps for itself.
fn curve_at(x: f32) -> f32 {
    let n = dp.curve.x;
    let base = dp.curve.y;
    if (n < 2u) {
        return x;
    }
    if (x <= look[base]) {
        return look[base + 1u];
    }
    if (x >= look[base + (n - 1u) * 2u]) {
        return x;
    }
    var lo = 0u;
    var hi = n - 1u;
    while (hi - lo > 1u) {
        let mid = (lo + hi) / 2u;
        if (look[base + mid * 2u] <= x) { lo = mid; } else { hi = mid; }
    }
    let ax = look[base + lo * 2u];
    let ay = look[base + lo * 2u + 1u];
    let bx = look[base + hi * 2u];
    let by = look[base + hi * 2u + 1u];
    let span = bx - ax;
    if (span <= 0.0) {
        return ay;
    }
    return ay + (by - ay) * (x - ax) / span;
}

@compute @workgroup_size(16, 16, 1)
fn demosaic_half_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= dp.cfa_dims.z || gid.y >= dp.cfa_dims.w) {
        return;
    }
    let base = vec2<u32>(gid.x * 2u, gid.y * 2u);
    let r_off = vec2<u32>(dp.cfa_dims.x & 1u, dp.cfa_dims.x >> 1u);
    let b_off = vec2<u32>(dp.cfa_dims.y & 1u, dp.cfa_dims.y >> 1u);

    let r = norm_at(base, r_off);
    let b = norm_at(base, b_off);
    // The two greens are the other two positions of the quad.
    var gsum = 0.0;
    for (var dy = 0u; dy < 2u; dy = dy + 1u) {
        for (var dx = 0u; dx < 2u; dx = dx + 1u) {
            let off = vec2<u32>(dx, dy);
            if (all(off == r_off) || all(off == b_off)) {
                continue;
            }
            gsum = gsum + norm_at(base, off);
        }
    }
    let g = gsum * 0.5;
    textureStore(out_img, vec2<i32>(gid.xy), vec4<f32>(develop(vec3<f32>(r, g, b)), 1.0));
}

// One photosite, normalized and floored at zero like `norm_at`. Coordinates
// past the edge reflect back in (-1 -> 1, size -> size - 2), which keeps the
// CFA colour of the site the kernel expected. The size is the even extent the
// half-res pass covers, so both passes see the same picture.
fn site(p: vec2<i32>) -> f32 {
    let size = vec2<i32>(i32(dp.cfa_dims.z) * 2, i32(dp.cfa_dims.w) * 2);
    var q = abs(p);
    q = select(q, 2 * (size - vec2<i32>(1)) - q, q >= size);
    let v = textureLoad(bayer, q, 0).x;
    return max((sample_value(v) - dp.black_range.x) * dp.black_range.y, 0.0);
}

// Full-resolution demosaic of `dp.window`, Malvar-He-Cutler: each missing
// colour is bilinear plus a correction from the site's own channel, as 5×5
// kernels (weights in eighths). Sharper than bilinear with little zippering,
// and one pass with no intermediate texture.
@compute @workgroup_size(16, 16, 1)
fn demosaic_full_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= dp.window.z || gid.y >= dp.window.w) {
        return;
    }
    let p = vec2<i32>(i32(dp.window.x + gid.x), i32(dp.window.y + gid.y));
    let par = vec2<u32>(u32(p.x) & 1u, u32(p.y) & 1u);
    let r_off = vec2<u32>(dp.cfa_dims.x & 1u, dp.cfa_dims.x >> 1u);
    let b_off = vec2<u32>(dp.cfa_dims.y & 1u, dp.cfa_dims.y >> 1u);

    let c = site(p);
    let h1 = site(p + vec2<i32>(-1, 0)) + site(p + vec2<i32>(1, 0));
    let v1 = site(p + vec2<i32>(0, -1)) + site(p + vec2<i32>(0, 1));
    let h2 = site(p + vec2<i32>(-2, 0)) + site(p + vec2<i32>(2, 0));
    let v2 = site(p + vec2<i32>(0, -2)) + site(p + vec2<i32>(0, 2));
    let d4 = site(p + vec2<i32>(-1, -1)) + site(p + vec2<i32>(1, -1))
           + site(p + vec2<i32>(-1, 1)) + site(p + vec2<i32>(1, 1));

    var rgb: vec3<f32>;
    if (all(par == r_off) || all(par == b_off)) {
        // Red or blue site: green from the four axial greens, the opposite
        // colour from the four diagonals.
        let g = (4.0 * c + 2.0 * (h1 + v1) - (h2 + v2)) / 8.0;
        let o = (6.0 * c + 2.0 * d4 - 1.5 * (h2 + v2)) / 8.0;
        rgb = select(vec3<f32>(o, g, c), vec3<f32>(c, g, o), all(par == r_off));
    } else {
        // Green site: one colour sits left and right of it, the other above
        // and below.
        let along_row = (5.0 * c + 4.0 * h1 - h2 - d4 + 0.5 * v2) / 8.0;
        let along_col = (5.0 * c + 4.0 * v1 - v2 - d4 + 0.5 * h2) / 8.0;
        let row_is_red = all(vec2<u32>(par.x ^ 1u, par.y) == r_off);
        rgb = select(vec3<f32>(along_col, c, along_row), vec3<f32>(along_row, c, along_col), row_is_red);
    }
    textureStore(out_img, vec2<i32>(gid.xy), vec4<f32>(develop(max(rgb, vec3<f32>(0.0))), 1.0));
}

// Normalized camera RGB (black subtracted, white = 1) to linear sRGB.
//
// White balance, highlight reconstruction, then the profile. Deliberately NO
// clamp: the target is rgba16float and every consumer clamps for itself
// (display.wgsl, histogram.wgsl). Clamping here would permanently zero the
// green channel of out-of-gamut saturated colour, pin the dark-channel term
// in dehaze_adaptive to 0, and make the histogram under-report clipping.
fn develop(raw: vec3<f32>) -> vec3<f32> {
    let r = raw.r;
    let g = raw.g;
    let b = raw.b;
    let wb_cam = raw * dp.wb.xyz;
    // Highlight reconstruction — mirrors `reconstruct_highlights` in lib.rs
    // exactly (the GPU/CPU parity tests enforce it). Lift each *clipped* channel
    // toward the pixel's brightest channel, keyed on the pre-WB raw value: a
    // blown neutral (all channels saturated) has every channel pulled to the peak
    // → grey, so it reads white instead of magenta; a genuinely coloured
    // highlight has its clipped channel already at the peak, so lifting it toward
    // itself is a no-op and the hue survives. Not a clamp — it never lowers a
    // channel, so dehaze and the clipping histogram are unaffected.
    let peak = max(wb_cam.r, max(wb_cam.g, wb_cam.b));
    // A float raw (an HDR merge) has no clipped sensor values: what is near 1.0 is
    // real radiance, kept as it is (the CPU path does the same).
    let cw = select(smoothstep(vec3<f32>(0.95), vec3<f32>(1.0), vec3<f32>(r, g, b)), vec3<f32>(0.0), dp.black_range.z > 0.5);
    let cam = mix(wb_cam, vec3<f32>(peak), cw);

    var srgb: vec3<f32>;
    if (dp.curve.z == 0u) {
        srgb = mul3(dp.cam_to_srgb0, dp.cam_to_srgb1, dp.cam_to_srgb2, cam);
    } else {
        var pp = mul3(dp.cam_to_pp0, dp.cam_to_pp1, dp.cam_to_pp2, cam);
        pp = apply_table(dp.hsm_dims, pp);
        if (dp.curve.x >= 2u) {
            pp = vec3<f32>(curve_at(pp.r), curve_at(pp.g), curve_at(pp.b));
        }
        pp = apply_table(dp.look_dims, pp);
        srgb = mul3(dp.pp_to_srgb0, dp.pp_to_srgb1, dp.pp_to_srgb2, pp);
    }
    return srgb;
}

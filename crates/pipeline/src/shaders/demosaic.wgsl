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
    return (sample_value(v) - dp.black_range.x) * dp.black_range.y; // signed: noise below black stays, so averages keep their mean (#999)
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
    textureStore(out_img, vec2<i32>(gid.xy), vec4<f32>(finish(vec3<f32>(r, g, b)), 1.0));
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
    return (sample_value(v) - dp.black_range.x) * dp.black_range.y; // signed: noise below black stays, so averages keep their mean (#999)
}

// Malvar-He-Cutler at sensor photosite `p`: each missing colour is bilinear plus a correction from the site's own
// channel, as 5×5 kernels (weights in eighths). Sharper than bilinear with little zippering, one pass with no
// intermediate texture. Not clamped.
fn mhc_at(p: vec2<i32>) -> vec3<f32> {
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
    return rgb;
}

// Full-resolution demosaic of `dp.window`, Malvar-He-Cutler (`mhc_at`).
@compute @workgroup_size(16, 16, 1)
fn demosaic_full_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= dp.window.z || gid.y >= dp.window.w) {
        return;
    }
    let p = vec2<i32>(i32(dp.window.x + gid.x), i32(dp.window.y + gid.y));
    textureStore(out_img, vec2<i32>(gid.xy), vec4<f32>(finish(mhc_at(p)), 1.0));
}

// RCD's direction score on the nine samples at offsets -4..4 along a line (s4 the photosite itself): the quadratic
// form of the reference, every pair of samples once. Generated from the table in rcd.rs.
fn rcd_score(s0: f32, s1: f32, s2: f32, s3: f32, s4: f32, s5: f32, s6: f32, s7: f32, s8: f32) -> f32 {
    let sum = s4 * s3 * -18.0 +
        s4 * s5 * -18.0 +
        s4 * s2 * -36.0 +
        s4 * s6 * -36.0 +
        s4 * s1 * 18.0 +
        s4 * s7 * 18.0 +
        s4 * s0 * -2.0 +
        s4 * s8 * -2.0 +
        s4 * s4 * 38.0 +
        s3 * s5 * -70.0 +
        s3 * s2 * -12.0 +
        s3 * s6 * 24.0 +
        s3 * s1 * -38.0 +
        s3 * s7 * 16.0 +
        s3 * s0 * 12.0 +
        s3 * s8 * -6.0 +
        s3 * s3 * 46.0 +
        s5 * s2 * 24.0 +
        s5 * s6 * -12.0 +
        s5 * s1 * 16.0 +
        s5 * s7 * -38.0 +
        s5 * s0 * -6.0 +
        s5 * s8 * 12.0 +
        s5 * s5 * 46.0 +
        s2 * s6 * 14.0 +
        s2 * s7 * -12.0 +
        s2 * s0 * -2.0 +
        s2 * s8 * 2.0 +
        s2 * s2 * 11.0 +
        s6 * s1 * -12.0 +
        s6 * s0 * 2.0 +
        s6 * s8 * -2.0 +
        s6 * s6 * 11.0 +
        s1 * s7 * 2.0 +
        s1 * s0 * -6.0 +
        s1 * s1 * 10.0 +
        s7 * s8 * -6.0 +
        s7 * s7 * 10.0 +
        s0 * s0 * 1.0 +
        s8 * s8 * 1.0;
    return max(sum, 1e-10);
}

// ---------------------------------------------------------------------------------------------------------------------
// RCD (Ratio Corrected Demosaicing, Luis Sanz Rodriguez, GPL-3.0; the CPU port is rcd.rs, which this mirrors). Several
// dispatches over a BAND of the window (a run of rows with RCD_FOOTPRINT rows more at each side where the window goes on),
// through f32 buffers, then `rcd_final_cs` develops the band's own rows. The mosaic is white balanced and scaled to
// 0..1 first (gain x `scale`), as RCD wants; the rim of the window RCD cannot reach is Malvar-He-Cutler.
// ---------------------------------------------------------------------------------------------------------------------

struct RcdParams {
    band: vec4<u32>,   // x = the band's first row, window-relative; y = its height; z = window width; w = window height
    own: vec4<u32>,    // x = first band row written; y = one past the last
    scale: vec4<f32>,  // x, y, z: the mosaic's multiplier at a red, green and blue site (the white balance gain over the largest); w: the matched sharpening amount
};
@group(1) @binding(0) var<uniform> rp: RcdParams;
@group(1) @binding(1) var<storage, read_write> cfa_b: array<f32>;
@group(1) @binding(2) var<storage, read_write> vh_b: array<f32>;
@group(1) @binding(3) var<storage, read_write> tmp_b: array<f32>;   // the low-pass mosaic, then the diagonal direction, then blue at green
@group(1) @binding(4) var<storage, read_write> g_b: array<f32>;     // green everywhere
@group(1) @binding(5) var<storage, read_write> x_b: array<f32>;     // the other of red and blue at red and blue sites, then red at green

const RCD_EPS: f32 = 1e-5;
const RCD_FOOTPRINT: i32 = 9;

fn rcd_w() -> i32 { return i32(rp.band.z); }
fn rcd_h() -> i32 { return i32(rp.band.y); }
fn rcd_i(x: i32, y: i32) -> i32 { return y * rcd_w() + x; }

// 0 red, 1 green, 2 blue at band position (x, y): the sensor's own parity.
fn rcd_fc(x: i32, y: i32) -> i32 {
    let par = vec2<u32>(u32(i32(dp.window.x) + x) & 1u, u32(i32(dp.window.y) + i32(rp.band.x) + y) & 1u);
    let r_off = vec2<u32>(dp.cfa_dims.x & 1u, dp.cfa_dims.x >> 1u);
    let b_off = vec2<u32>(dp.cfa_dims.y & 1u, dp.cfa_dims.y >> 1u);
    if (all(par == r_off)) { return 0; }
    if (all(par == b_off)) { return 2; }
    return 1;
}

fn rcd_gain(c: i32) -> f32 {
    if (c == 0) { return rp.scale.x; }
    if (c == 2) { return rp.scale.z; }
    return rp.scale.y;
}

fn rcd_refined(buf_is_vh: bool, i: i32) -> f32 {
    let w = rcd_w();
    var centre: f32;
    var around: f32;
    if (buf_is_vh) {
        centre = vh_b[i];
        around = 0.25 * (vh_b[i - w - 1] + vh_b[i - w + 1] + vh_b[i + w - 1] + vh_b[i + w + 1]);
    } else {
        centre = tmp_b[i];
        around = 0.25 * (tmp_b[i - w - 1] + tmp_b[i - w + 1] + tmp_b[i + w - 1] + tmp_b[i + w + 1]);
    }
    if (abs(0.5 - centre) < abs(0.5 - around)) { return around; }
    return centre;
}

fn rcd_line_score(i: i32, step: i32) -> f32 {
    return rcd_score(cfa_b[i - 4 * step], cfa_b[i - 3 * step], cfa_b[i - 2 * step], cfa_b[i - step], cfa_b[i],
                     cfa_b[i + step], cfa_b[i + 2 * step], cfa_b[i + 3 * step], cfa_b[i + 4 * step]);
}

// Whether window photosite (x, gy) is one RCD reaches (the window's outer RCD_FOOTPRINT photosites are not).
fn rcd_inside(x: i32, gy: i32) -> bool {
    return gy >= RCD_FOOTPRINT && gy + RCD_FOOTPRINT < i32(rp.band.w) && x >= RCD_FOOTPRINT && x + RCD_FOOTPRINT < rcd_w();
}

// Pass 0: the band's mosaic, normalised, white balanced and scaled.
@compute @workgroup_size(16, 16, 1)
fn rcd_prep_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = i32(gid.x);
    let y = i32(gid.y);
    if (x >= rcd_w() || y >= rcd_h()) { return; }
    let p = vec2<i32>(i32(dp.window.x) + x, i32(dp.window.y) + i32(rp.band.x) + y);
    cfa_b[rcd_i(x, y)] = site(p) * rcd_gain(rcd_fc(x, y));
}

// Pass 1: vertical against horizontal (rows and columns 4 in), and the low-pass mosaic at red and blue sites (2 in).
@compute @workgroup_size(16, 16, 1)
fn rcd_dir_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = i32(gid.x);
    let y = i32(gid.y);
    let w = rcd_w();
    let h = rcd_h();
    if (x >= w || y >= h) { return; }
    let i = rcd_i(x, y);
    var vh = 0.0;
    if (x >= 4 && x < w - 4 && y >= 4 && y < h - 4) {
        let v = rcd_line_score(i, w);
        let hz = rcd_line_score(i, 1);
        vh = v / (v + hz);
    }
    vh_b[i] = vh;
    var lpf = 0.0;
    if (x >= 2 && x < w - 2 && y >= 2 && y < h - 2 && rcd_fc(x, y) != 1) {
        lpf = 0.25 * cfa_b[i]
            + 0.125 * (cfa_b[i - w] + cfa_b[i + w] + cfa_b[i - 1] + cfa_b[i + 1])
            + 0.0625 * (cfa_b[i - w - 1] + cfa_b[i - w + 1] + cfa_b[i + w - 1] + cfa_b[i + w + 1]);
    }
    tmp_b[i] = lpf;
}

fn rcd_est(i: i32, near: i32, far: i32) -> f32 {
    let nb = cfa_b[i + near];
    let a = tmp_b[i];
    let b = tmp_b[i + far];
    return nb * (1.0 + (a - b) / (RCD_EPS + a + b));
}

// Pass 2: green at the red and blue sites; the green sites keep their own sample. Zero at a red or blue site not reached.
@compute @workgroup_size(16, 16, 1)
fn rcd_green_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = i32(gid.x);
    let y = i32(gid.y);
    let w = rcd_w();
    let h = rcd_h();
    if (x >= w || y >= h) { return; }
    let i = rcd_i(x, y);
    let c = rcd_fc(x, y);
    if (c == 1) {
        g_b[i] = cfa_b[i];
        return;
    }
    if (x < 4 || x >= w - 4 || y < 4 || y >= h - 4) {
        g_b[i] = 0.0;
        return;
    }
    let disc = rcd_refined(true, i);
    let w2 = 2 * w;
    let w3 = 3 * w;
    let w4 = 4 * w;
    let gv = abs(cfa_b[i - w] - cfa_b[i + w]);
    let gh = abs(cfa_b[i - 1] - cfa_b[i + 1]);
    let n_grad = RCD_EPS + gv + abs(cfa_b[i] - cfa_b[i - w2]) + abs(cfa_b[i - w] - cfa_b[i - w3]) + abs(cfa_b[i - w2] - cfa_b[i - w4]);
    let s_grad = RCD_EPS + gv + abs(cfa_b[i] - cfa_b[i + w2]) + abs(cfa_b[i + w] - cfa_b[i + w3]) + abs(cfa_b[i + w2] - cfa_b[i + w4]);
    let w_grad = RCD_EPS + gh + abs(cfa_b[i] - cfa_b[i - 2]) + abs(cfa_b[i - 1] - cfa_b[i - 3]) + abs(cfa_b[i - 2] - cfa_b[i - 4]);
    let e_grad = RCD_EPS + gh + abs(cfa_b[i] - cfa_b[i + 2]) + abs(cfa_b[i + 1] - cfa_b[i + 3]) + abs(cfa_b[i + 2] - cfa_b[i + 4]);
    let n_est = rcd_est(i, -w, -w2);
    let s_est = rcd_est(i, w, w2);
    let w_est = rcd_est(i, -1, -2);
    let e_est = rcd_est(i, 1, 2);
    let v_est = (s_grad * n_est + n_grad * s_est) / (n_grad + s_grad);
    let h_est = (w_grad * e_est + e_grad * w_est) / (e_grad + w_grad);
    g_b[i] = clamp(disc * h_est + (1.0 - disc) * v_est, -1.0, 1.0);
}

// Pass 3: the two diagonals against each other at red and blue sites (overwrites the low-pass mosaic).
@compute @workgroup_size(16, 16, 1)
fn rcd_diag_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = i32(gid.x);
    let y = i32(gid.y);
    let w = rcd_w();
    let h = rcd_h();
    if (x >= w || y >= h) { return; }
    let i = rcd_i(x, y);
    var pq = 0.0;
    if (x >= 4 && x < w - 4 && y >= 4 && y < h - 4 && rcd_fc(x, y) != 1) {
        let p = rcd_line_score(i, w + 1);
        let q = rcd_line_score(i, w - 1);
        pq = p / (p + q);
    }
    tmp_b[i] = pq;
}

// Pass 4: red at blue sites and blue at red sites, from the diagonal colour differences.
@compute @workgroup_size(16, 16, 1)
fn rcd_across_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = i32(gid.x);
    let y = i32(gid.y);
    let w = rcd_w();
    let h = rcd_h();
    if (x >= w || y >= h) { return; }
    let i = rcd_i(x, y);
    var out = 0.0;
    if (x >= 4 && x < w - 4 && y >= 4 && y < h - 4 && rcd_fc(x, y) != 1) {
        let disc = rcd_refined(false, i);
        let w1 = w;
        let w2 = 2 * w;
        let w3 = 3 * w;
        // the diagonal neighbours are sites of the other colour: their own sample is `cfa`
        let nw_grad = RCD_EPS + abs(cfa_b[i - w1 - 1] - cfa_b[i + w1 + 1]) + abs(cfa_b[i - w1 - 1] - cfa_b[i - w3 - 3]) + abs(g_b[i] - g_b[i - w2 - 2]);
        let ne_grad = RCD_EPS + abs(cfa_b[i - w1 + 1] - cfa_b[i + w1 - 1]) + abs(cfa_b[i - w1 + 1] - cfa_b[i - w3 + 3]) + abs(g_b[i] - g_b[i - w2 + 2]);
        let sw_grad = RCD_EPS + abs(cfa_b[i + w1 - 1] - cfa_b[i - w1 + 1]) + abs(cfa_b[i + w1 - 1] - cfa_b[i + w3 - 3]) + abs(g_b[i] - g_b[i + w2 - 2]);
        let se_grad = RCD_EPS + abs(cfa_b[i + w1 + 1] - cfa_b[i - w1 - 1]) + abs(cfa_b[i + w1 + 1] - cfa_b[i + w3 + 3]) + abs(g_b[i] - g_b[i + w2 + 2]);
        let nw_est = cfa_b[i - w1 - 1] - g_b[i - w1 - 1];
        let ne_est = cfa_b[i - w1 + 1] - g_b[i - w1 + 1];
        let sw_est = cfa_b[i + w1 - 1] - g_b[i + w1 - 1];
        let se_est = cfa_b[i + w1 + 1] - g_b[i + w1 + 1];
        let p_est = (nw_grad * se_est + se_grad * nw_est) / (nw_grad + se_grad);
        let q_est = (ne_grad * sw_est + sw_grad * ne_est) / (ne_grad + sw_grad);
        out = clamp(g_b[i] + (1.0 - disc) * p_est + disc * q_est, -1.0, 1.0);
    }
    x_b[i] = out;
}

// The colour `c` (0 red, 2 blue) at a red or blue site `j` at band position (jx, jy): its own sample, or the one pass 4 made.
fn rcd_rb(j: i32, jx: i32, jy: i32, c: i32) -> f32 {
    if (rcd_fc(jx, jy) == c) { return cfa_b[j]; }
    return x_b[j];
}

// Pass 5: red and blue at the green sites, from the cardinal colour differences (red goes to x_b, blue to tmp_b).
@compute @workgroup_size(16, 16, 1)
fn rcd_atgreen_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = i32(gid.x);
    let y = i32(gid.y);
    let w = rcd_w();
    let h = rcd_h();
    if (x >= w || y >= h) { return; }
    let i = rcd_i(x, y);
    if (rcd_fc(x, y) != 1) { return; }
    var red = 0.0;
    var blue = 0.0;
    if (x >= 4 && x < w - 4 && y >= 4 && y < h - 4) {
        let disc = rcd_refined(true, i);
        let w2 = 2 * w;
        let w3 = 3 * w;
        for (var k = 0; k < 2; k = k + 1) {
            let c = select(0, 2, k == 1);
            let n_grad = RCD_EPS + abs(g_b[i] - g_b[i - w2]) + abs(rcd_rb(i - w, x, y - 1, c) - rcd_rb(i + w, x, y + 1, c)) + abs(rcd_rb(i - w, x, y - 1, c) - rcd_rb(i - w3, x, y - 3, c));
            let s_grad = RCD_EPS + abs(g_b[i] - g_b[i + w2]) + abs(rcd_rb(i + w, x, y + 1, c) - rcd_rb(i - w, x, y - 1, c)) + abs(rcd_rb(i + w, x, y + 1, c) - rcd_rb(i + w3, x, y + 3, c));
            let w_grad = RCD_EPS + abs(g_b[i] - g_b[i - 2]) + abs(rcd_rb(i - 1, x - 1, y, c) - rcd_rb(i + 1, x + 1, y, c)) + abs(rcd_rb(i - 1, x - 1, y, c) - rcd_rb(i - 3, x - 3, y, c));
            let e_grad = RCD_EPS + abs(g_b[i] - g_b[i + 2]) + abs(rcd_rb(i + 1, x + 1, y, c) - rcd_rb(i - 1, x - 1, y, c)) + abs(rcd_rb(i + 1, x + 1, y, c) - rcd_rb(i + 3, x + 3, y, c));
            let n_est = rcd_rb(i - w, x, y - 1, c) - g_b[i - w];
            let s_est = rcd_rb(i + w, x, y + 1, c) - g_b[i + w];
            let w_est = rcd_rb(i - 1, x - 1, y, c) - g_b[i - 1];
            let e_est = rcd_rb(i + 1, x + 1, y, c) - g_b[i + 1];
            let v_est = (n_grad * s_est + s_grad * n_est) / (n_grad + s_grad);
            let h_est = (e_grad * w_est + w_grad * e_est) / (e_grad + w_grad);
            let v = clamp(g_b[i] + (1.0 - disc) * v_est + disc * h_est, -1.0, 1.0);
            if (c == 0) { red = v; } else { blue = v; }
        }
    }
    x_b[i] = red;
    tmp_b[i] = blue;
}

// Pass 6: the demosaiced colour of the band's own rows and one row more each side (the matched sharpening reads them),
// in the white balanced, scaled domain, into buffers that are free by now: red into vh_b, green into g_b, blue into cfa_b.
// RCD inside the window's rim of RCD_FOOTPRINT photosites, Malvar-He-Cutler in it.
@compute @workgroup_size(16, 16, 1)
fn rcd_assemble_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = i32(gid.x);
    let y = i32(gid.y);
    let w = rcd_w();
    if (x >= w || y >= rcd_h()) { return; }
    if (y < i32(rp.own.x) - 1 || y > i32(rp.own.y)) { return; }
    let gy = i32(rp.band.x) + y; // the row in the window
    let i = rcd_i(x, y);
    var v: vec3<f32>;
    if (rcd_inside(x, gy)) {
        let c = rcd_fc(x, y);
        if (c == 1) {
            v = vec3<f32>(x_b[i], cfa_b[i], tmp_b[i]);
        } else if (c == 0) {
            v = vec3<f32>(cfa_b[i], g_b[i], x_b[i]);
        } else {
            v = vec3<f32>(x_b[i], g_b[i], cfa_b[i]);
        }
    } else {
        v = mhc_at(vec2<i32>(i32(dp.window.x) + x, i32(dp.window.y) + gy)) * vec3<f32>(rp.scale.x, rp.scale.y, rp.scale.z);
    }
    vh_b[i] = v.x;
    g_b[i] = v.y;
    cfa_b[i] = v.z;
}

// The matched sharpening's blur radius, photosites (`rcd::match_sharpen`; the amount is `rp.scale.w`).
const MATCH_SIGMA: f32 = 0.6;

fn rcd_luma(x: i32, gy: i32) -> f32 {
    let cx = clamp(x, 0, rcd_w() - 1);
    let cy = clamp(gy, 0, i32(rp.band.w) - 1) - i32(rp.band.x);
    let i = rcd_i(cx, cy);
    return 0.25 * (vh_b[i] + 2.0 * g_b[i] + cfa_b[i]);
}

// Pass 7: the band's own rows, matched-sharpened (luma only, inside the rim) and developed.
@compute @workgroup_size(16, 16, 1)
fn rcd_match_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = i32(gid.x);
    let y = i32(gid.y);
    let w = rcd_w();
    if (x >= w || u32(y) < rp.own.x || u32(y) >= rp.own.y) { return; }
    let gy = i32(rp.band.x) + y;
    let i = rcd_i(x, y);
    var v = vec3<f32>(vh_b[i], g_b[i], cfa_b[i]);
    if (rcd_inside(x, gy) && rp.scale.w != 0.0) {
        let e = exp(-1.0 / (2.0 * MATCH_SIGMA * MATCH_SIGMA));
        let c = exp(-2.0 / (2.0 * MATCH_SIGMA * MATCH_SIGMA));
        let blur = (rcd_luma(x, gy)
            + e * (rcd_luma(x - 1, gy) + rcd_luma(x + 1, gy) + rcd_luma(x, gy - 1) + rcd_luma(x, gy + 1))
            + c * (rcd_luma(x - 1, gy - 1) + rcd_luma(x + 1, gy - 1) + rcd_luma(x - 1, gy + 1) + rcd_luma(x + 1, gy + 1)))
            / (1.0 + 4.0 * e + 4.0 * c);
        v = v + vec3<f32>(rp.scale.w * (rcd_luma(x, gy) - blur));
    }
    let raw = v / vec3<f32>(rp.scale.x, rp.scale.y, rp.scale.z);
    textureStore(out_img, vec2<i32>(x, gy), vec4<f32>(finish(raw), 1.0));
}

// What the demosaic entry points store. Normally the developed pixel; with `dp.curve.w == 1` (#933: the deep-denoise task's strips) the
// normalised camera RGB itself (black subtracted, white = 1, no white balance, no profile): the model's input. `develop_cs` below turns
// such texels, denoised, into the developed ones the window holds.
fn finish(raw: vec3<f32>) -> vec3<f32> {
    if (dp.curve.w == 1u) {
        return raw; // signed, as the filter made it: no clamp at black here (#933, LightCraft #2598 finding 1)
    }
    return develop(raw); // signed: the one clamp is at the top of `graded_color` (#999)
}

// #933: develop texels that are already normalised camera RGB: `bayer` is then an Rgba16Uint texture holding half-float bit patterns (red,
// green, blue, unused), `dp.window.zw` its size; the answer is what `demosaic_full_cs` would have stored for those colours, written at
// `dp.window.xy` + the texel's own position (a band of a bigger texture).
@compute @workgroup_size(16, 16, 1)
fn develop_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= dp.window.z || gid.y >= dp.window.w) {
        return;
    }
    let t = textureLoad(bayer, vec2<i32>(gid.xy), 0);
    let c = vec3<f32>(unpack2x16float(t.x).x, unpack2x16float(t.y).x, unpack2x16float(t.z).x);
    textureStore(out_img, vec2<i32>(gid.xy) + vec2<i32>(i32(dp.window.x), i32(dp.window.y)), vec4<f32>(develop(max(c, vec3<f32>(0.0))), 1.0));
}

// #1067 (Trained denoise Amount): the plain picture and the cleaned one are mixed on NORMALISED CAMERA RGB, before white balance, the highlight
// reconstruction and the profile, and the mix is developed as a window is. `bayer` (an Rgba16Uint texture of half-float bit patterns, as for
// `develop_cs`) holds the cleaned texels at the invocation's own position; `mix_plain` is the plain demosaic's camera RGB (signed, as the filter
// made it) at `dp.window.xy` + that position, which is also where the answer goes. The amount is `dp.wb.w`: 0 gives the plain picture exactly
// (develop of the plain), 1 the cleaned one as `develop_cs` makes it (the cleaned texels are clamped at black, as there).
@group(0) @binding(4) var mix_plain: texture_2d<f32>;

@compute @workgroup_size(16, 16, 1)
fn mix_develop_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= dp.window.z || gid.y >= dp.window.w) {
        return;
    }
    let t = textureLoad(bayer, vec2<i32>(gid.xy), 0);
    let clean = max(vec3<f32>(unpack2x16float(t.x).x, unpack2x16float(t.y).x, unpack2x16float(t.z).x), vec3<f32>(0.0));
    let at = vec2<i32>(gid.xy) + vec2<i32>(i32(dp.window.x), i32(dp.window.y));
    let plain = textureLoad(mix_plain, at, 0).rgb;
    textureStore(out_img, at, vec4<f32>(develop(plain * (1.0 - dp.wb.w) + clean * dp.wb.w), 1.0));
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
    // A body whose data is linear above its stated white (the R5, #1000) puts its real top, in the same units, in black_range.w; anything not above 1.0 is 1.0.
    let top = select(1.0, dp.black_range.w, dp.black_range.w > 1.0);
    let cw = select(smoothstep(vec3<f32>(0.95 * top), vec3<f32>(top), vec3<f32>(r, g, b)), vec3<f32>(0.0), dp.black_range.z > 0.5);
    let cam = mix(wb_cam, vec3<f32>(peak), cw);

    var srgb: vec3<f32>;
    if (dp.curve.z == 0u) {
        srgb = mul3(dp.cam_to_srgb0, dp.cam_to_srgb1, dp.cam_to_srgb2, cam);
    } else {
        // The look tables are built for light >= 0: they see the positive part; what is below black (noise) goes through the same matrices
        // linearly and is added after (#999).
        let neg = min(cam, vec3<f32>(0.0));
        var pp = mul3(dp.cam_to_pp0, dp.cam_to_pp1, dp.cam_to_pp2, max(cam, vec3<f32>(0.0)));
        pp = apply_table(dp.hsm_dims, pp);
        if (dp.curve.x >= 2u) {
            pp = vec3<f32>(curve_at(pp.r), curve_at(pp.g), curve_at(pp.b));
        }
        pp = apply_table(dp.look_dims, pp);
        srgb = mul3(dp.pp_to_srgb0, dp.pp_to_srgb1, dp.pp_to_srgb2, pp);
        if (any(neg < vec3<f32>(0.0))) {
            srgb = srgb + mul3(dp.pp_to_srgb0, dp.pp_to_srgb1, dp.pp_to_srgb2, mul3(dp.cam_to_pp0, dp.cam_to_pp1, dp.cam_to_pp2, neg));
        }
    }
    return srgb;
}

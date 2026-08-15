// Half-resolution Bayer demosaic: each 2×2 sensor quad becomes one linear
// sRGB pixel (R, mean of the two Gs, B) — black-level subtracted,
// white-balanced, and put through the camera's colour profile.
//
// Mirrors `demosaic_half` in lib.rs, which shares the profile maths via
// `ColorProfile::apply`; the parity test at the bottom of lib.rs enforces it. Mirrors the CPU `demosaic_half` math exactly so the two
// paths are visually indistinguishable (modulo f16 storage rounding).

struct DemosaicParams {
    wb: vec4<f32>,          // premultiplied gains (wr, 1.0, wb, 0); normalized on CPU
    black_range: vec4<f32>, // x = black level, y = 1.0 / range
    cfa_dims: vec4<u32>,    // x = r_off packed (x | y<<1), y = b_off packed, z = half_w, w = half_h
    // Camera RGB -> linear sRGB, one row per 16-byte slot (w unused). Identity
    // when the camera has no known profile. Applied AFTER white balance, which
    // is why a neutral (1,1,1) must survive it unchanged — see color.rs.
    cam_to_srgb0: vec4<f32>,
    cam_to_srgb1: vec4<f32>,
    cam_to_srgb2: vec4<f32>,
};

@group(0) @binding(0) var bayer: texture_2d<u32>;
@group(0) @binding(1) var out_img: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var<uniform> dp: DemosaicParams;

fn norm_at(base: vec2<u32>, off: vec2<u32>) -> f32 {
    let v = textureLoad(bayer, vec2<i32>(base + off), 0).x;
    return max((f32(v) - dp.black_range.x) * dp.black_range.y, 0.0);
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

    // White balance, then the camera's colour profile. Deliberately NO clamp:
    // the target is rgba16float and every consumer clamps for itself
    // (display.wgsl, histogram.wgsl). Clamping here would permanently zero the
    // green channel of out-of-gamut saturated colour, turn a blown neutral
    // magenta (a per-channel clamp shifts hue), pin the dark-channel term in
    // dehaze_adaptive to 0, and make the histogram under-report clipping.
    let cam = vec3<f32>(r, g, b) * dp.wb.xyz;
    let srgb = vec3<f32>(
        dot(dp.cam_to_srgb0.xyz, cam),
        dot(dp.cam_to_srgb1.xyz, cam),
        dot(dp.cam_to_srgb2.xyz, cam),
    );
    textureStore(out_img, vec2<i32>(gid.xy), vec4<f32>(srgb, 1.0));
}

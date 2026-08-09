// Half-resolution Bayer demosaic: each 2×2 sensor quad becomes one linear RGB
// pixel (R, mean of the two Gs, B), black-level subtracted, white-balanced,
// clamped to [0,1]. Mirrors the CPU `demosaic_half` math exactly so the two
// paths are visually indistinguishable (modulo f16 storage rounding).

struct DemosaicParams {
    wb: vec4<f32>,          // premultiplied gains (wr, 1.0, wb, 0); normalized on CPU
    black_range: vec4<f32>, // x = black level, y = 1.0 / range
    cfa_dims: vec4<u32>,    // x = r_off packed (x | y<<1), y = b_off packed, z = half_w, w = half_h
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

    let rgb = min(vec3<f32>(r, g, b) * dp.wb.xyz, vec3<f32>(1.0));
    textureStore(out_img, vec2<i32>(gid.xy), vec4<f32>(rgb, 1.0));
}

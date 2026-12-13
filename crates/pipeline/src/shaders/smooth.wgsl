// Smooth's field (#907): the GPU twin of crates/pipeline/src/smooth.rs `field`. Rust concatenates pipeline_common.wgsl in front of this file (the
// same way histogram.wgsl is built), so the masks are evaluated by the very code the display uses (apply_masks).
//
// The field is a coarse, SQUARE grid over the whole picture (SMOOTH_SIDE x SMOOTH_SIDE texels, the picture stretched to it), built per edit in
// compute passes over rgba32float scratch planes; every pass is one entry here, with its own slot of `sp`:
//   smooth_input_cs   (W*L, W, L)        W = the masks' summed alpha * Smooth strength (0..1), 0 under SMOOTH_WEIGHT_MIN; L the scene luminance
//   smooth_blur_cs    a separable Gaussian, one axis a pass, 4 channels; the frame's edge is zero (a weighted sum) or replicated (the feather)
//   smooth_lit_cs     (core*L, core, core): the pixels that are not a cast shadow under the first broad level
//   smooth_final_cs   (log2 of the lit mask's broad luminance, the feathered weight M, 0, 1) into the filterable rgba16float plane
// The display reads the plane (binding 10 of pipeline_common.wgsl) in `smooth_flatten`.

struct SmoothParams {
    size: vec2<u32>,   // the grid
    axis: u32,         // 0 across, 1 down (the blur)
    replicate: u32,    // 1: the frame's edge is replicated; 0: outside is zero
    sigma: vec2<f32>,  // the blur's sigma in texels, across and down
    lod: f32,          // the mip level a texel's input is read at (one texel's worth of picture)
    drop_ev: f32,      // a lit pixel is not more than this under the broad level
    weight_min: f32,
    pad0: f32,
    pad1: f32,
    pad2: f32,
}

@group(0) @binding(20) var s_a: texture_2d<f32>;
@group(0) @binding(21) var s_b: texture_2d<f32>;
@group(0) @binding(22) var s_c: texture_2d<f32>;
@group(0) @binding(23) var s_dst: texture_storage_2d<rgba32float, write>;
@group(0) @binding(24) var s_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(25) var<uniform> sp: SmoothParams;

fn s_inside(gid: vec3<u32>) -> bool {
    return gid.x < sp.size.x && gid.y < sp.size.y;
}

@compute @workgroup_size(8, 8, 1)
fn smooth_input_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!s_inside(gid)) {
        return;
    }
    let suv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(sp.size);
    let raw = max(textureSampleLevel(img, samp, suv, sp.lod).rgb, vec3<f32>(0.0)); // signed below black (#999): the masks and the lit mask read light >= 0
    G_POS = to_display(suv, i32(params.masks.z)); // the picture's own space, as display.wgsl and histogram.wgsl set it
    apply_masks(white_balance(raw, params.orient_wb_sat.y, params.orient_wb_sat.z));
    var w = clamp(G_LOCAL.smooth_w, 0.0, 1.0);
    if (w < sp.weight_min) {
        w = 0.0;
    }
    let l = max(luma(raw), 1e-5);
    textureStore(s_dst, vec2<i32>(gid.xy), vec4<f32>(l * w, w, l, 0.0));
}

fn s_load(x: i32, y: i32) -> vec4<f32> {
    let w = i32(sp.size.x);
    let h = i32(sp.size.y);
    if (sp.replicate == 1u) {
        return textureLoad(s_a, vec2<i32>(clamp(x, 0, w - 1), clamp(y, 0, h - 1)), 0);
    }
    if (x < 0 || y < 0 || x >= w || y >= h) {
        return vec4<f32>(0.0);
    }
    return textureLoad(s_a, vec2<i32>(x, y), 0);
}

@compute @workgroup_size(8, 8, 1)
fn smooth_blur_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!s_inside(gid)) {
        return;
    }
    let sg = select(sp.sigma.x, sp.sigma.y, sp.axis == 1u);
    let x = i32(gid.x);
    let y = i32(gid.y);
    if (sg < 0.3) {
        textureStore(s_dst, vec2<i32>(gid.xy), s_load(x, y));
        return;
    }
    let r = i32(ceil(sg * 3.0));
    var sum = vec4<f32>(0.0);
    var norm = 0.0;
    for (var d = -r; d <= r; d = d + 1) {
        let k = exp(-f32(d * d) / (2.0 * sg * sg));
        norm = norm + k;
        let v = select(s_load(x + d, y), s_load(x, y + d), sp.axis == 1u);
        sum = sum + v * k;
    }
    textureStore(s_dst, vec2<i32>(gid.xy), sum / norm);
}

// s_a: (W*L, W, L) of the input; s_b: the first broad level (num, den); s_c: the 8 px blur of L (its z)
@compute @workgroup_size(8, 8, 1)
fn smooth_lit_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!s_inside(gid)) {
        return;
    }
    let p = vec2<i32>(gid.xy);
    let a = textureLoad(s_a, p, 0);
    let b = textureLoad(s_b, p, 0);
    let near = textureLoad(s_c, p, 0).z;
    var out = vec4<f32>(0.0);
    if (a.y > 0.0) {
        var broad = a.z;
        if (b.y > 1e-4) {
            broad = b.x / b.y;
        }
        if (log2(near / max(broad, 1e-5)) > -sp.drop_ev) {
            out = vec4<f32>(a.z * a.y, a.y, a.y, 0.0);
        }
    }
    textureStore(s_dst, p, out);
}

// s_a: the lit mask's weighted sums (num, den) at the broad sigma; s_b: the feathered weight (its z); s_c: the input (its z, L)
@compute @workgroup_size(8, 8, 1)
fn smooth_final_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!s_inside(gid)) {
        return;
    }
    let p = vec2<i32>(gid.xy);
    let f = textureLoad(s_a, p, 0);
    let m = textureLoad(s_b, p, 0).z;
    var large = log2(max(textureLoad(s_c, p, 0).z, 1e-5));
    if (f.y > 1e-4) {
        large = log2(max(f.x / f.y, 1e-5));
    }
    textureStore(s_out, p, vec4<f32>(large, clamp(m, 0.0, 1.0), 0.0, 1.0));
}

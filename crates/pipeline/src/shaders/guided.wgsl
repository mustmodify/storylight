// The edge-aware base plane for Highlights and Shadows (#650; LightCraft's guided filter,
// docs/design/lightcraft-comparison.md section 3.2): the working image's log2 luminance,
// smoothed by a self-guided filter (He et al.) so that it follows an edge instead of blurring
// across it. Highlights and Shadows weigh a pixel by this local brightness, not its own, so a
// bright speckle in shade keeps its own (high) base and comes down, while the texture inside a
// bright region keeps its contrast (all of it gets the same gain) and no halo forms at a hard edge.
//
// Run once after a photo's mip chain is built, on a mip level of at most about 1024 px on its long
// side. The steps, each its own compute pass over rgba32float scratch planes:
//   luma_cs   (L, L*L)               from the image level
//   box_h/v   mean of both, radius r (a box filter in two separable passes)
//   ab_cs     a = var / (var + eps), b = mean_L * (1 - a)
//   box_h/v   mean of a and b
//   final_cs  base = mean_a * L + mean_b        into the filterable rgba16float plane (red)

struct Gp {
    // x, y: the plane's size; z: the box radius in texels; w: unused.
    size: vec4<u32>,
    // x: eps, in EV squared (log2 luminance squared); yzw unused.
    eps: vec4<f32>,
}

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var src2: texture_2d<f32>;
@group(0) @binding(2) var dst: texture_storage_2d<rgba32float, write>;
@group(0) @binding(3) var<uniform> gp: Gp;

fn inside(gid: vec3<u32>) -> bool {
    return gid.x < gp.size.x && gid.y < gp.size.y;
}

@compute @workgroup_size(8, 8, 1)
fn luma_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!inside(gid)) {
        return;
    }
    let c = textureLoad(src, vec2<u32>(gid.xy), 0).rgb;
    let y = max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4);
    let l = log2(y);
    textureStore(dst, vec2<i32>(gid.xy), vec4<f32>(l, l * l, 0.0, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn box_h_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!inside(gid)) {
        return;
    }
    let r = i32(gp.size.z);
    let w = i32(gp.size.x);
    var sum = vec4<f32>(0.0);
    for (var d = -r; d <= r; d = d + 1) {
        let x = clamp(i32(gid.x) + d, 0, w - 1);
        sum = sum + textureLoad(src, vec2<i32>(x, i32(gid.y)), 0);
    }
    textureStore(dst, vec2<i32>(gid.xy), sum / f32(2 * r + 1));
}

@compute @workgroup_size(8, 8, 1)
fn box_v_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!inside(gid)) {
        return;
    }
    let r = i32(gp.size.z);
    let h = i32(gp.size.y);
    var sum = vec4<f32>(0.0);
    for (var d = -r; d <= r; d = d + 1) {
        let y = clamp(i32(gid.y) + d, 0, h - 1);
        sum = sum + textureLoad(src, vec2<i32>(i32(gid.x), y), 0);
    }
    textureStore(dst, vec2<i32>(gid.xy), sum / f32(2 * r + 1));
}

@compute @workgroup_size(8, 8, 1)
fn ab_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!inside(gid)) {
        return;
    }
    let m = textureLoad(src, vec2<u32>(gid.xy), 0);
    let variance = max(m.y - m.x * m.x, 0.0);
    let a = variance / (variance + gp.eps.x);
    textureStore(dst, vec2<i32>(gid.xy), vec4<f32>(a, m.x * (1.0 - a), 0.0, 1.0));
}

// The result goes to a filterable rgba16float plane the display samples; its own bind layout.
@group(1) @binding(0) var out_plane: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8, 1)
fn final_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!inside(gid)) {
        return;
    }
    let ab = textureLoad(src, vec2<u32>(gid.xy), 0);
    let l = textureLoad(src2, vec2<u32>(gid.xy), 0).x;
    if (gp.size.w == 1u) {
        // #991 check 2 (test-only): the plain Gaussian of the log luminance, which the box passes left in the first channel
        textureStore(out_plane, vec2<i32>(gid.xy), vec4<f32>(ab.x, 0.0, 0.0, 1.0));
        return;
    }
    textureStore(out_plane, vec2<i32>(gid.xy), vec4<f32>(ab.x * l + ab.y, 0.0, 0.0, 1.0));
}

// Develop histogram: buckets the SAME graded colour pipeline the display
// shader paints (graded_color, from pipeline_common.wgsl -- Rust
// concatenates it onto this file at shader-module build time) into 256
// buckets per channel (R, G, B, luma). Deliberately skips vignette/grain
// (position-dependent finishing touches, not part of the tonal edit) and
// orientation/letterbox (a histogram doesn't care how the image is rotated
// or fit into the viewport) -- just the graded content, at its native
// resolution.

@group(0) @binding(3) var<storage, read_write> buckets: array<atomic<u32>, 1024>;

@compute @workgroup_size(16, 16, 1)
fn histogram_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dims = textureDimensions(img);
    if (gid.x >= dims.x || gid.y >= dims.y) {
        return;
    }
    let suv = (vec2<f32>(gid.xy) + vec2<f32>(0.5)) / vec2<f32>(dims);
    let raw = textureLoad(img, vec2<i32>(gid.xy), 0).rgb;
    var c = graded_color(raw, suv);
    c = pow(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));

    let r = min(u32(c.r * 256.0), 255u);
    let g = min(u32(c.g * 256.0), 255u);
    let b = min(u32(c.b * 256.0), 255u);
    let l = min(u32(luma(c) * 256.0), 255u);
    atomicAdd(&buckets[r], 1u);
    atomicAdd(&buckets[256u + g], 1u);
    atomicAdd(&buckets[512u + b], 1u);
    atomicAdd(&buckets[768u + l], 1u);
}

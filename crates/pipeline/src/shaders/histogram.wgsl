// Develop histogram: buckets the SAME graded colour pipeline the display
// shader paints (graded_color, from pipeline_common.wgsl -- Rust
// concatenates it onto this file at shader-module build time) into 256
// buckets per channel (R, G, B, luma). Deliberately skips the vignette
// (a position-dependent finishing touch, not part of the tonal edit) and the
// letterbox (a histogram doesn't care how the image is fit into the viewport)
// -- just the graded content, at its native resolution.
//
// It DOES respect the crop. A histogram is a claim about the picture in front
// of you, so counting pixels you have cropped away is simply wrong: crop a
// blown sky out of frame and the spike has to go with it. That costs this pass
// the one thing it used to be able to ignore -- orientation -- because the crop
// rect lives in display space, so every image-space pixel has to be mapped back
// into the frame to know whether it survives.

@group(0) @binding(3) var<storage, read_write> buckets: array<atomic<u32>, 1040>;

/// Each workgroup (16 x 16 pixels) counts into its own copy of the buckets in
/// workgroup memory and adds the copy to `buckets` once at the end. Counting
/// straight into `buckets` made every pixel of the image (four adds each)
/// contend for the same 1024 global addresses, and a flat sky is one address;
/// this keeps the contention inside a workgroup, and a workgroup touches the
/// global buckets only for the buckets it filled. The counts are integers, so
/// the result is exactly the same as counting globally.
var<workgroup> local_buckets: array<atomic<u32>, 1040>;

/// Does this image-space pixel land inside the crop? Walks display.wgsl's
/// mapping backwards: undo the orientation, undo the flips (self-inverse), then
/// undo the rotate-about-the-crop-centre and the crop offset to land in frame
/// space, where the test is just the unit square.
fn inside_crop(suv: vec2<f32>) -> bool {
    let crop = params.crop;
    let flags = i32(params.geom.w);
    // Whole frame, no straighten, no flips: nothing to test, and this is the
    // overwhelmingly common case.
    if (crop.z >= 0.999 && crop.w >= 0.999 && abs(params.geom.y) < 1e-6 && (flags & 3) == 0) {
        return true;
    }
    var uv = to_display(suv, i32(params.orient_wb_sat.x));
    if ((flags & 1) != 0) { uv.x = 1.0 - uv.x; }
    if ((flags & 2) != 0) { uv.y = 1.0 - uv.y; }

    let aspect = max(params.geom.z, 1e-6);
    let centre = crop.xy + crop.zw * 0.5;
    let d = uv - centre;
    // Inverse rotation: the forward pass turns by +theta, so turn by -theta.
    var q = vec2<f32>(d.x * aspect, d.y);
    q = vec2<f32>(q.x * params.geom.x + q.y * params.geom.y,
                  -q.x * params.geom.y + q.y * params.geom.x);
    let t = vec2<f32>(q.x / aspect, q.y) / max(crop.zw, vec2<f32>(1e-6)) + vec2<f32>(0.5);
    return t.x >= 0.0 && t.x <= 1.0 && t.y >= 0.0 && t.y <= 1.0;
}

@compute @workgroup_size(16, 16, 1)
fn histogram_cs(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
) {
    // Every invocation of the workgroup reaches both barriers (a barrier must be
    // in uniform control flow), so a pixel that is off the image or outside the
    // crop just counts nothing instead of returning early.
    for (var i = li; i < 1040u; i += 256u) {
        atomicStore(&local_buckets[i], 0u);
    }
    workgroupBarrier();

    let dims = textureDimensions(img);
    // A sampled read (#1024) counts one texel of every `stride` x `stride` block, the one at its middle, a point sample of the full-size
    // image (not an average): `vig_misc.y`, a slot the vignette does not use and the histogram skips it anyway. Stride 1 (an exact
    // read; the slot is 0 on every other draw) is every texel, as before.
    let stride = max(u32(params.vig_misc.y + 0.5), 1u);
    let px = gid.xy * stride + vec2<u32>(stride / 2u);
    if (px.x < dims.x && px.y < dims.y) {
        let suv = (vec2<f32>(px) + vec2<f32>(0.5)) / vec2<f32>(dims);
        if (inside_crop(suv)) {
            let raw = textureLoad(img, vec2<i32>(px), 0).rgb;
            // The lens's falloff lifted, as on screen: the corners are not a darker tone.
            let lens_gain = select(1.0, lens_vignette_gain(suv), (i32(params.lens_geom.w) & 2) != 0);
            G_POS = to_display(suv, i32(params.masks.z)); // the same place display.wgsl sets: the EXIF-oriented picture
            var c = graded_color(raw * lens_gain, suv);
            c = display_encode(c);

            let r = min(u32(c.r * 256.0), 255u);
            let g = min(u32(c.g * 256.0), 255u);
            let b = min(u32(c.b * 256.0), 255u);
            let l = min(u32(luma(c) * 256.0), 255u);
            atomicAdd(&local_buckets[r], 1u);
            atomicAdd(&local_buckets[256u + g], 1u);
            atomicAdd(&local_buckets[512u + b], 1u);
            atomicAdd(&local_buckets[768u + l], 1u);
            // The Color Mixer's pies (#1081): vig_misc.z asks this read to also add, per band, the weight the mixer would move the colour by (its
            // hue falloff and chroma gate, 256 = a whole pixel) at the colour as it ENTERS the mixer, and the pixels it counted. Else nothing.
            if (params.vig_misc.z > 0.5) {
                let bw = hsl_band_share_weights(G_HSL_IN);
                for (var k = 0u; k < 8u; k = k + 1u) {
                    atomicAdd(&local_buckets[1024u + k], u32(bw[k] * 256.0 + 0.5));
                }
                atomicAdd(&local_buckets[1032u], 1u);
            }
        }
    }
    workgroupBarrier();

    for (var i = li; i < 1040u; i += 256u) {
        let n = atomicLoad(&local_buckets[i]);
        if (n > 0u) {
            atomicAdd(&buckets[i], n);
        }
    }
}

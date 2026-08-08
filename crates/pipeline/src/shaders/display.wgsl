// Storylight display shader — Phase 0.
// Samples the linear-light image texture, applies exposure + contrast,
// letterboxes to the viewport, and encodes to the swapchain.

struct Params {
    // x: exposure in EV, y: contrast (-1..1), z/w: letterbox scale (uv span of image in viewport space)
    ev_contrast: vec4<f32>,
    // x: EXIF orientation (1 normal, 3 = 180, 6 = 90 CW, 8 = 270 CW)
    misc: vec4<f32>,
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
    // Fullscreen triangle
    var out: VsOut;
    let x = f32(i32(vi & 1u) * 4 - 1);
    let y = f32(i32(vi >> 1u) * 4 - 1);
    out.pos = vec4<f32>(x, -y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (y + 1.0) * 0.5);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let scale = params.ev_contrast.zw;
    // Map viewport uv into image uv with aspect-fit letterboxing.
    let uv = (in.uv - vec2<f32>(0.5)) / scale + vec2<f32>(0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4<f32>(0.055, 0.055, 0.062, 1.0);
    }
    // Orientation is applied here rather than by shuffling pixels on the CPU,
    // so rotated images cost nothing to display.
    let o = i32(params.misc.x);
    var suv = uv;
    if (o == 3) { suv = vec2<f32>(1.0 - uv.x, 1.0 - uv.y); }
    else if (o == 6) { suv = vec2<f32>(uv.y, 1.0 - uv.x); }
    else if (o == 8) { suv = vec2<f32>(1.0 - uv.y, uv.x); }
    var c = textureSample(img, samp, suv).rgb;

    // Exposure: linear gain in EV.
    c = c * exp2(params.ev_contrast.x);

    // Contrast: pivot around middle grey (0.18) in log space.
    let k = 1.0 + params.ev_contrast.y;
    let pivot = vec3<f32>(0.18);
    c = max(c, vec3<f32>(1e-6));
    c = pivot * pow(c / pivot, vec3<f32>(k));

    // Encode to display (sRGB-ish gamma; swapchain format is non-sRGB).
    c = pow(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
    return vec4<f32>(c, 1.0);
}

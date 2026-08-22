// Storylight display shader.
//
// The shared per-pixel colour pipeline (white balance through colour boost)
// lives in pipeline_common.wgsl -- Rust concatenates it onto this file at
// shader-module build time (see Viewport::new in pipeline.rs), and onto
// histogram.wgsl too, so the two can never drift apart. This file adds the
// position-dependent finishing touches that only make sense on screen:
// letterboxing, EXIF orientation, vignette, film grain.
//
// Texture/Clarity/Dehaze/Encrisp (in the shared pipeline) read the working
// texture's mip chain (built by the mipgen compute pass after demosaic) via
// `textureSampleLevel` at a nonzero LOD -- a real blur made of neighbouring
// pixels, not a per-pixel approximation. Sharpening/noise reduction still
// need their own pass and are absent.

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

    // Progressive-open preview (vig_grain.w == 1): the bound texture is the
    // camera's embedded JPEG, already sRGB-encoded and oriented, so blit it
    // straight through — no grading, no re-encode.
    if (params.vig_grain.w > 0.5) {
        return vec4<f32>(textureSample(img, samp, suv).rgb, 1.0);
    }

    let raw = textureSample(img, samp, suv).rgb;
    var c = graded_color(raw, suv);
    c = vignette(c, uv, params.curve_vig.y, params.curve_vig.z, params.curve_vig.w, params.vig_grain.x);
    c = grain(c, in.pos.xy, params.vig_grain.y, params.vig_grain.z);

    c = pow(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
    return vec4<f32>(c, 1.0);
}

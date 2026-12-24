// Storylight display shader.
//
// The shared per-pixel colour pipeline (white balance through colour boost)
// lives in pipeline_common.wgsl -- Rust concatenates it onto this file at
// shader-module build time (see `display_pipeline` in lib.rs), and onto
// histogram.wgsl too, so the two can never drift apart. This file adds the
// position-dependent finishing touches that only make sense on screen:
// letterboxing, EXIF orientation, vignette.
//
// ORDER (JW, #688): the lens correction comes first. The pixel is read where the lens profile says it was (distortion
// and lateral CA resample at `lens_read`), and the vignetting gain multiplies the linear sample before anything else
// touches it: lens -> white balance -> camera matrix or profile -> Light sliders -> tone curve -> colour sliders ->
// effects -> the user's Effects vignette (after the crop; a different thing from the lens's) -> output. Auto and the
// look match measure this order. histogram.wgsl reads the same way. docs/architecture/pipeline.md.
//
// Texture/Clarity/Dehaze/Encrisp (in the shared pipeline) read the working
// texture's mip chain (built by the mipgen compute pass after demosaic) via
// `textureSampleLevel` at a nonzero LOD -- a real blur made of neighbouring
// pixels, not a per-pixel approximation. That LOD follows the screen's mip
// level (`view_lod`, set in fs_main from how much the picture is shrunk): the
// pixel itself is drawn from that level, so a blur at a fixed level would equal
// the pixel once the picture is shown that small and Texture would do nothing.
// The top level of the chain clamps the read (see the LOD_* constants), so past
// that the blur stops following the screen. Zoomed in, `view_lod` is 0 and the
// blur is the base level of the working image. The histogram has no screen and
// leaves `view_lod` at 0, so it stays at the working-image level. Capture
// sharpening (`sharpen_ratio`) reads the pixel's own neighbours.
//
// Zoomed in past the half-resolution working image, the pixel itself comes
// from a full-resolution window instead (`sample_raw`). Noise reduction is a
// compute pass (denoise.wgsl) over both the window and the working image, so
// the centre pixel and sharpening's neighbours are the same denoised pixels
// at every zoom.

// Part of the sensor demosaiced at full resolution (Rust's `Detail`), for a
// pane that shows the photo bigger than the half-resolution working image.
// `params.detail` says where it sits; a 1×1 stand-in is bound when there is
// none.
@group(0) @binding(3) var detail_img: texture_2d<f32>;

// The working image's pixels as shown: its denoised copy (with mips) when
// noise reduction is on, else the working image itself.
@group(0) @binding(4) var shown_img: texture_2d<f32>;

// The un-graded pixel at `suv`: from the full-resolution window where this
// draw has one and it covers `suv`, else from the working image — each
// denoised, when noise reduction is on. Everything that needs neighbours
// (Texture, Clarity, Dehaze) still reads the working image's own pyramid, so
// those look the same at every zoom.
// What the sharpening, the lens fringe reads and the grading see: the texels as the filter left them (signed, below black included, so a
// bilinear tap keeps its mean), clamped at black here, before anything nonlinear (#999).
fn sample_raw(suv: vec2<f32>) -> vec3<f32> {
    return clamp_near_black(sample_raw_signed(suv));
}

fn sample_raw_signed(suv: vec2<f32>) -> vec3<f32> {
    let working = textureSample(shown_img, samp, suv).rgb;
    let r = params.detail;
    if (r.z <= 0.0 || r.w <= 0.0) {
        return working;
    }
    let local = (suv - r.xy) / r.zw;
    if (any(local < vec2<f32>(0.0)) || any(local > vec2<f32>(1.0))) {
        return working;
    }
    return textureSampleLevel(detail_img, samp, local, 0.0).rgb;
}

// Capture sharpening: an unsharp mask on luminance. The blur is a 3×3 binomial
// kernel stretched to the radius, which is in photosites (`params.sharpen.yz`
// holds it in texture coordinates), so it means the same at every zoom; its
// taps go through `sample_raw`, so zoomed in it sharpens the full-resolution
// pixels. Returned as a brightness ratio, which fs_main applies to the graded
// pixel's brightness only. Masking keeps it off flat areas (skin,
// sky, shadow grain): 0 sharpens everywhere, 1 only clear edges. At fit view
// the taps fall closer than a screen pixel and it shows little — like
// Lightroom, judge sharpening zoomed in.
fn sharpen_ratio(suv: vec2<f32>, raw: vec3<f32>) -> f32 {
    let amount = params.sharpen.x;
    if (amount <= 0.0) {
        return 1.0;
    }
    let du = vec2<f32>(params.sharpen.y, 0.0);
    let dv = vec2<f32>(0.0, params.sharpen.z);
    let l = luma(raw);
    let e = luma(sample_raw(suv + du));
    let w = luma(sample_raw(suv - du));
    let s = luma(sample_raw(suv + dv));
    let n = luma(sample_raw(suv - dv));
    let ne = luma(sample_raw(suv + du - dv));
    let nw = luma(sample_raw(suv - du - dv));
    let se = luma(sample_raw(suv + du + dv));
    let sw = luma(sample_raw(suv - du + dv));
    let blur = (4.0 * l + 2.0 * (e + w + s + n) + ne + nw + se + sw) / 16.0;

    // Masking's edge test, in the brightness you SEE: after Exposure and
    // gamma-encoded. That keeps it off shadow grain — a dark area on screen
    // shows its noise as small differences, however large the noise is next
    // to the tiny linear values — and makes a frame pushed up from
    // underexposure behave like one exposed right. A Sobel gradient (three
    // neighbours a side) so one noisy photosite doesn't count as an edge.
    let k = exp2(params.ev_contrast.x);
    let enc = vec4<f32>(1.0 / 2.2);
    let east = pow(max(vec4<f32>(ne, e, e, se) * k, vec4<f32>(0.0)), enc);
    let west = pow(max(vec4<f32>(nw, w, w, sw) * k, vec4<f32>(0.0)), enc);
    let south = pow(max(vec4<f32>(sw, s, s, se) * k, vec4<f32>(0.0)), enc);
    let north = pow(max(vec4<f32>(nw, n, n, ne) * k, vec4<f32>(0.0)), enc);
    let gx = dot(east - west, vec4<f32>(0.25));
    let gy = dot(south - north, vec4<f32>(0.25));
    let edge = abs(gx) + abs(gy);
    let t = params.sharpen.w * 0.12;
    let mask = select(smoothstep(t * 0.5, t, edge), 1.0, t <= 0.0);

    let sharpened = l + amount * (l - blur) * mask;
    // A soft limit, in stops: close to the ratio itself up to about a stop,
    // easing towards ±2 stops beyond, so a high Amount keeps getting
    // stronger without an edge or a hot pixel pinning into a hard halo.
    let stops = log2(max(sharpened, 1e-6) / max(l, 1e-6));
    return exp2(stops / sqrt(1.0 + stops * stops * 0.25));
}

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

// Crop-tool guides, drawn in frame space (`t`, 0..1 over whatever the viewport
// is letterboxing). Only ever called while the crop tool is open, where the
// frame is the WHOLE image so the rectangle has room around it to drag.
// Line widths come from `fwidth`, so they stay one-ish pixel at any zoom
// without the shader needing to know the viewport's size in pixels.
fn crop_guides(c: vec3<f32>, t: vec2<f32>, crop: vec4<f32>) -> vec3<f32> {
    let lo = crop.xy;
    let hi = crop.xy + crop.zw;
    let inside = t.x >= lo.x && t.x <= hi.x && t.y >= lo.y && t.y <= hi.y;

    // Everything outside the crop still shows, but held back, so you can see
    // what you are giving up.
    var col = select(c * 0.34, c, inside);

    let wx = fwidth(t.x);
    let wy = fwidth(t.y);

    // The crop border.
    let on_v = (abs(t.x - lo.x) < wx || abs(t.x - hi.x) < wx) && t.y >= lo.y - wy && t.y <= hi.y + wy;
    let on_h = (abs(t.y - lo.y) < wy || abs(t.y - hi.y) < wy) && t.x >= lo.x - wx && t.x <= hi.x + wx;
    if (on_v || on_h) {
        return mix(col, vec3<f32>(1.0), 0.85);
    }

    // Corner handles: short thick brackets rather than dots, because they read
    // as "grab the corner" and stay visible over a bright or a dark photo.
    let hlen = 0.045;  // bracket arm length, as a fraction of the crop
    let hthick = 3.0;  // in line widths
    let arm_x = hlen * crop.z;
    let arm_y = hlen * crop.w;
    let near_lx = abs(t.x - lo.x) < wx * hthick;
    let near_hx = abs(t.x - hi.x) < wx * hthick;
    let near_ly = abs(t.y - lo.y) < wy * hthick;
    let near_hy = abs(t.y - hi.y) < wy * hthick;
    let in_arm_x = (t.x >= lo.x && t.x <= lo.x + arm_x) || (t.x <= hi.x && t.x >= hi.x - arm_x);
    let in_arm_y = (t.y >= lo.y && t.y <= lo.y + arm_y) || (t.y <= hi.y && t.y >= hi.y - arm_y);
    if (((near_lx || near_hx) && in_arm_y) || ((near_ly || near_hy) && in_arm_x)) {
        return vec3<f32>(1.0);
    }

    // Composition guides, inside the crop only and fainter than the border.
    // Which one is bits 3-4 of the flags: 0 thirds, 1 golden ratio (phi), 2
    // diagonals, 3 off.
    let guide = (i32(params.geom.w) >> 3) & 3;
    if (inside && guide != 3) {
        let size = max(crop.zw, vec2<f32>(1e-6));
        let u = (t - lo) / size;
        let du = vec2<f32>(wx, wy) / size;
        var hit = false;
        if (guide == 2) {
            // Diagonals corner to corner: |u.x - u.y| and |u.x + u.y - 1|.
            let d1 = abs(u.x - u.y);
            let d2 = abs(u.x + u.y - 1.0);
            let w = max(du.x, du.y) * 1.4;
            hit = d1 < w || d2 < w;
        } else {
            // Thirds at 1/3, golden at 1/phi^2 — the same two-line-each-way
            // shape, just moved in to 0.382 / 0.618.
            let a = select(0.3333, 0.382, guide == 1);
            let b = 1.0 - a;
            hit = abs(u.x - a) < du.x || abs(u.x - b) < du.x
               || abs(u.y - a) < du.y || abs(u.y - b) < du.y;
        }
        if (hit) {
            col = mix(col, vec3<f32>(1.0), 0.28);
        }
    }
    return col;
}

// A 5×7 pixel font for the zoom trail's size labels and the zoom badge — just what they need:
// 0-9, then '×' (10), space (11), '%' (12) and '.' (13); the badge's words (#958) add '·' (14), '▸' (15), '…' (16), '(' (17), ')' (18),
// 'R' (19), 'a'-'z' (20-45), '+' (46) and '-' (47). The label band reads only the first fourteen. Seven rows per glyph, top first, 5 bits
// per row with the leftmost pixel in bit 4. A font file and a text renderer
// would be a lot of machinery for twelve glyphs.
var<private> FONT: array<u32, 336> = array<u32, 336>(
    0x0Eu, 0x11u, 0x13u, 0x15u, 0x19u, 0x11u, 0x0Eu, // 0
    0x04u, 0x0Cu, 0x04u, 0x04u, 0x04u, 0x04u, 0x0Eu, // 1
    0x0Eu, 0x11u, 0x01u, 0x02u, 0x04u, 0x08u, 0x1Fu, // 2
    0x1Fu, 0x02u, 0x04u, 0x02u, 0x01u, 0x11u, 0x0Eu, // 3
    0x02u, 0x06u, 0x0Au, 0x12u, 0x1Fu, 0x02u, 0x02u, // 4
    0x1Fu, 0x10u, 0x1Eu, 0x01u, 0x01u, 0x11u, 0x0Eu, // 5
    0x06u, 0x08u, 0x10u, 0x1Eu, 0x11u, 0x11u, 0x0Eu, // 6
    0x1Fu, 0x01u, 0x02u, 0x04u, 0x08u, 0x08u, 0x08u, // 7
    0x0Eu, 0x11u, 0x11u, 0x0Eu, 0x11u, 0x11u, 0x0Eu, // 8
    0x0Eu, 0x11u, 0x11u, 0x0Fu, 0x01u, 0x02u, 0x0Cu, // 9
    0x00u, 0x11u, 0x0Au, 0x04u, 0x0Au, 0x11u, 0x00u, // ×
    0x00u, 0x00u, 0x00u, 0x00u, 0x00u, 0x00u, 0x00u, // space
    0x19u, 0x19u, 0x02u, 0x04u, 0x08u, 0x13u, 0x13u, // %
    0x00u, 0x00u, 0x00u, 0x00u, 0x00u, 0x0Cu, 0x0Cu, // .
    0x00u, 0x00u, 0x00u, 0x04u, 0x00u, 0x00u, 0x00u, // ·
    0x10u, 0x18u, 0x1Cu, 0x1Eu, 0x1Cu, 0x18u, 0x10u, // ▸
    0x00u, 0x00u, 0x00u, 0x00u, 0x00u, 0x00u, 0x15u, // …
    0x02u, 0x04u, 0x08u, 0x08u, 0x08u, 0x04u, 0x02u, // (
    0x08u, 0x04u, 0x02u, 0x02u, 0x02u, 0x04u, 0x08u, // )
    0x1Eu, 0x11u, 0x11u, 0x1Eu, 0x14u, 0x12u, 0x11u, // R
    0x00u, 0x00u, 0x0Eu, 0x01u, 0x0Fu, 0x11u, 0x0Fu, // a
    0x10u, 0x10u, 0x16u, 0x19u, 0x11u, 0x11u, 0x1Eu, // b
    0x00u, 0x00u, 0x0Eu, 0x10u, 0x10u, 0x11u, 0x0Eu, // c
    0x01u, 0x01u, 0x0Du, 0x13u, 0x11u, 0x11u, 0x0Fu, // d
    0x00u, 0x00u, 0x0Eu, 0x11u, 0x1Fu, 0x10u, 0x0Eu, // e
    0x06u, 0x09u, 0x08u, 0x1Cu, 0x08u, 0x08u, 0x08u, // f
    0x00u, 0x0Fu, 0x11u, 0x11u, 0x0Fu, 0x01u, 0x0Eu, // g
    0x10u, 0x10u, 0x16u, 0x19u, 0x11u, 0x11u, 0x11u, // h
    0x04u, 0x00u, 0x0Cu, 0x04u, 0x04u, 0x04u, 0x0Eu, // i
    0x02u, 0x00u, 0x06u, 0x02u, 0x02u, 0x12u, 0x0Cu, // j
    0x10u, 0x10u, 0x12u, 0x14u, 0x18u, 0x14u, 0x12u, // k
    0x0Cu, 0x04u, 0x04u, 0x04u, 0x04u, 0x04u, 0x0Eu, // l
    0x00u, 0x00u, 0x1Au, 0x15u, 0x15u, 0x15u, 0x15u, // m
    0x00u, 0x00u, 0x16u, 0x19u, 0x11u, 0x11u, 0x11u, // n
    0x00u, 0x00u, 0x0Eu, 0x11u, 0x11u, 0x11u, 0x0Eu, // o
    0x00u, 0x00u, 0x1Eu, 0x11u, 0x1Eu, 0x10u, 0x10u, // p
    0x00u, 0x00u, 0x0Fu, 0x11u, 0x0Fu, 0x01u, 0x01u, // q
    0x00u, 0x00u, 0x16u, 0x19u, 0x10u, 0x10u, 0x10u, // r
    0x00u, 0x00u, 0x0Fu, 0x10u, 0x0Eu, 0x01u, 0x1Eu, // s
    0x08u, 0x08u, 0x1Cu, 0x08u, 0x08u, 0x09u, 0x06u, // t
    0x00u, 0x00u, 0x11u, 0x11u, 0x11u, 0x13u, 0x0Du, // u
    0x00u, 0x00u, 0x11u, 0x11u, 0x11u, 0x0Au, 0x04u, // v
    0x00u, 0x00u, 0x11u, 0x11u, 0x15u, 0x15u, 0x0Au, // w
    0x00u, 0x00u, 0x11u, 0x0Au, 0x04u, 0x0Au, 0x11u, // x
    0x00u, 0x00u, 0x11u, 0x11u, 0x0Fu, 0x01u, 0x0Eu, // y
    0x00u, 0x00u, 0x1Fu, 0x02u, 0x04u, 0x08u, 0x1Fu, // z
    0x00u, 0x04u, 0x04u, 0x1Fu, 0x04u, 0x04u, 0x00u, // +
    0x00u, 0x00u, 0x00u, 0x1Fu, 0x00u, 0x00u, 0x00u, // -
);

fn label_code(i: u32) -> u32 {
    let word = select(u32(params.label.x), u32(params.label.y), i >= 6u);
    return (word >> (4u * (i % 6u))) & 15u;
}

// The badge's glyph codes (#958): six bits each, four to a float, twelve floats in badge_a, badge_b and badge_c; 63 ends the text.
fn badge_code(i: u32) -> u32 {
    var w = array<f32, 12>(
        params.badge_a.x, params.badge_a.y, params.badge_a.z, params.badge_a.w,
        params.badge_b.x, params.badge_b.y, params.badge_b.z, params.badge_b.w,
        params.badge_c.x, params.badge_c.y, params.badge_c.z, params.badge_c.w,
    );
    return (u32(w[i / 4u]) >> (6u * (i % 4u))) & 63u;
}

// The zoom trail's size label: light text centred in a dark band under a pane.
// `pos` is the fragment's framebuffer position.
fn label_band(pos: vec2<f32>, bg: vec4<f32>) -> vec4<f32> {
    var n = 0u;
    for (var i = 0u; i < 12u; i = i + 1u) {
        if (label_code(i) == 15u) { break; }
        n = i + 1u;
    }
    let s = max(params.label.z, 1.0);
    let band = params.band;
    let text_w = f32(n) * 6.0 * s - s; // 5 px glyphs with a 1 px gap
    let origin = vec2<f32>(
        floor(band.x + (band.z - text_w) * 0.5),
        floor(band.y + (band.w - 7.0 * s) * 0.5),
    );
    let local = pos - origin;
    if (local.x < 0.0 || local.y < 0.0 || local.x >= text_w || local.y >= 7.0 * s) {
        return bg;
    }
    let gi = u32(local.x / (6.0 * s));
    let cx = u32((local.x - f32(gi) * 6.0 * s) / s);
    let cy = u32(local.y / s);
    if (gi >= n || cx >= 5u || cy >= 7u) {
        return bg;
    }
    let row = FONT[min(label_code(gi), 13u) * 7u + cy];
    if (((row >> (4u - cx)) & 1u) == 1u) {
        return vec4<f32>(0.82, 0.82, 0.84, 1.0);
    }
    return bg;
}

// The zoom percentage (#624), over the photo: white digits on a dark backing (#832: the photo darkened by BADGE_BACKING, the same
// 55% black as the full view's pill), so they read on any picture, light and busy ones included. A photo draw
// with `params.label.w == 2` carries it: `label` is the glyph codes and the size of a font pixel, `band` the badge's rectangle in
// framebuffer px (the text and one font pixel round it). Every other draw leaves `col` as it is.
const BADGE_BACKING = 0.55;
fn badge_over(pos: vec2<f32>, col: vec4<f32>) -> vec4<f32> {
    if (params.label.w < 1.5) { return col; }
    let r = params.band;
    let local = pos - r.xy;
    if (local.x < 0.0 || local.y < 0.0 || local.x >= r.z || local.y >= r.w) {
        return col;
    }
    var n = 0u;
    for (var i = 0u; i < 48u; i = i + 1u) {
        if (badge_code(i) == 63u) { break; }
        n = i + 1u;
    }
    let s = max(params.label.z, 1.0);
    let t = local - vec2<f32>(s, s);
    let text_w = f32(n) * 6.0 * s - s;
    if (t.x >= 0.0 && t.y >= 0.0 && t.x < text_w && t.y < 7.0 * s) {
        let gi = u32(t.x / (6.0 * s));
        let cx = u32((t.x - f32(gi) * 6.0 * s) / s);
        let cy = u32(t.y / s);
        if (gi < n && cx < 5u && cy < 7u) {
            let row = FONT[min(badge_code(gi), 47u) * 7u + cy];
            if (((row >> (4u - cx)) & 1u) == 1u) {
                return vec4<f32>(1.0, 1.0, 1.0, 1.0);
            }
        }
    }
    return vec4<f32>(mix(col.rgb, vec3<f32>(0.0), BADGE_BACKING), 1.0);
}

// Lens correction (#604; lens.rs is the same maths on the CPU). Everything is in
// the texture's own coordinates, with radii in half-shorter-side units (1 at half
// the shorter side) times `lens_geom.x`.
// `g(r)` of `Rd = r * g(r)`: the distortion model in `lens_dist`.
fn lens_distortion_gain(r: f32) -> f32 {
    let kind = i32(params.lens_dist.x);
    let k = params.lens_dist.yzw;
    let r2 = r * r;
    if (kind == 1) { return 1.0 - k.x + k.x * r2; }
    if (kind == 2) { return 1.0 + k.x * r2 + k.y * r2 * r2; }
    if (kind == 3) { return k.x * r * r2 + k.y * r2 + k.z * r + 1.0 - k.x - k.y - k.z; }
    return 1.0;
}

// Where the output pixel at `suv` reads the source: the green channel, or red or
// blue through their own radial scale `scale` (v, c, b) when `tca`.
fn lens_read(suv: vec2<f32>, tca: bool, scale: vec3<f32>) -> vec2<f32> {
    let u = lens_units() * params.lens_geom.x;
    var n = (suv - vec2<f32>(0.5)) * u / max(params.lens_geom.y, 1e-3);
    if (tca) {
        let r = length(n);
        n = n * (scale.x + scale.y * r + scale.z * r * r);
    }
    if ((i32(params.lens_geom.w) & 4) != 0) {
        n = n * lens_distortion_gain(length(n));
    }
    return vec2<f32>(0.5) + n / u;
}

// How dark each place goes while a small selection is shown, over the output frame (masks.rs fade_field; display only, #855).
@group(0) @binding(9) var fade_field: texture_2d<f32>;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let bg = vec4<f32>(0.055, 0.055, 0.062, 1.0);
    if (params.label.w > 0.5 && params.label.w < 1.5) {
        return label_band(in.pos.xy, bg);
    }
    var c = photo_pixel(in);
    if (G_OUTSIDE) {
        c = G_OUTSIDE_COLOR;
    }
    return badge_over(in.pos.xy, c);
}

// Set by `photo_pixel` for a fragment that is off the picture but within two pixels of it: it is shaded as if on the
// picture and coloured with this afterwards (#1129). A `textureSample` or derivative is the difference across a 2x2 block
// of pixels, and at the edge of an odd-sized picture half of that block is off it: when those left early, the last row was
// drawn from a far mip level (seen on the software adapter).
var<private> G_OUTSIDE: bool = false;
var<private> G_OUTSIDE_COLOR: vec4<f32>;

// The photo (or the dark between panes) at one fragment: everything the display draws except the label bands and the badge over it.
fn photo_pixel(in: VsOut) -> vec4<f32> {
    let bg = vec4<f32>(0.055, 0.055, 0.062, 1.0);
    let scale = params.ev_contrast.zw;

    // `tv` spans what this pane shows (`params.view`), letterboxed into it.
    let tv = (in.uv - vec2<f32>(0.5)) / scale + vec2<f32>(0.5);
    let tv_off = tv.x < 0.0 || tv.x > 1.0 || tv.y < 0.0 || tv.y > 1.0;
    let tv_near = fwidth(tv) * 2.0;
    // `t` spans the output frame: the crop rect normally, the whole image while
    // the crop tool is open (Rust picks which by how it letterboxes — see
    // Viewport::render). A zoomed pane shows only `params.view` of it, so
    // everything below — straighten, vignette, crop guides — works in the same
    // frame coordinates at any zoom.
    let t = params.view.xy + tv * params.view.zw;

    let crop = params.crop;
    let ca = params.geom.x;
    let sa = params.geom.y;
    let aspect = max(params.geom.z, 1e-6);
    let flags = i32(params.geom.w);
    let cropping = (flags & 4) != 0;

    // Frame space -> display space. Straighten rotates the CONTENT about the
    // crop's centre, which is what makes the crop rectangle sit still while the
    // photo turns under it. The rotation is done in a square space (x scaled by
    // the display aspect) or it would shear instead of rotate.
    let centre = crop.xy + crop.zw * 0.5;
    let d = select(t - centre, (t - vec2<f32>(0.5)) * crop.zw, !cropping);
    var q = vec2<f32>(d.x * aspect, d.y);
    q = vec2<f32>(q.x * ca - q.y * sa, q.x * sa + q.y * ca);
    var uv = centre + vec2<f32>(q.x / aspect, q.y);

    // User flips, about the image centre and after the rotation, so flipping a
    // straightened photo mirrors the picture rather than the correction.
    if ((flags & 1) != 0) { uv.x = 1.0 - uv.x; }
    if ((flags & 2) != 0) { uv.y = 1.0 - uv.y; }

    // Both derivatives are taken before any return (#1129).
    let uv_near = fwidth(uv) * 2.0;
    if (any(tv < -tv_near) || any(tv > vec2<f32>(1.0) + tv_near)) {
        return bg;
    }
    let uv_off = uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0;
    if (tv_off) {
        G_OUTSIDE = true;
        G_OUTSIDE_COLOR = bg;
    } else if (uv_off) {
        // Outside the picture — only reachable with a straighten angle, and
        // only while cropping, since effective_crop keeps the sampled rect in.
        G_OUTSIDE = true;
        G_OUTSIDE_COLOR = select(bg, vec4<f32>(crop_guides(bg.rgb, t, crop), 1.0), cropping);
    }
    if (any(uv < -uv_near) || any(uv > vec2<f32>(1.0) + uv_near)) {
        return G_OUTSIDE_COLOR;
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

    // Progressive-open preview (vig_misc.w == 1): the bound texture is the
    // camera's embedded JPEG, already sRGB-encoded and oriented, so blit it
    // straight through — no grading, no re-encode.
    if (params.vig_misc.w > 0.5) {
        return vec4<f32>(textureSample(img, samp, suv).rgb, 1.0);
    }

    // Lens correction: the pixel is read where the lens put it. Red and blue read
    // at their own radial scale when the profile has lateral CA; the source
    // pixel is lifted by the lens's falloff.
    let lens_bits = i32(params.lens_geom.w);
    let suv_out = suv;
    var vgain = 1.0;
    if (lens_bits != 0) {
        suv = lens_read(suv_out, false, vec3<f32>(1.0, 0.0, 0.0));
        if ((lens_bits & 2) != 0) { vgain = lens_vignette_gain(suv); }
    }

    // How many mip levels the screen shrinks the picture by: the level
    // `sample_raw`'s `textureSample` draws the pixel from. Texture and Clarity
    // read their blur this many levels above their own (see `view_lod`).
    // `shown_img` is the working image or its denoised copy, which has the
    // working image's size and mip count, so these dimensions are those of the
    // `img` whose mips the blur reads. Where the full-resolution window draws,
    // the picture is magnified and this is 0.
    let texels = suv * vec2<f32>(textureDimensions(shown_img));
    view_lod = max(log2(max(length(dpdx(texels)), length(dpdy(texels)))), 0.0);

    // Zoomed in, the window `sample_raw` reads is already denoised (the
    // denoise pass), and sharpening's taps read the same pixels, so it crisps
    // the picture rather than the grain.
    var raw = sample_raw(suv);
    if ((lens_bits & 1) != 0) {
        raw = vec3<f32>(
            sample_raw(lens_read(suv_out, true, params.lens_tca_r.xyz)).r,
            raw.g,
            sample_raw(lens_read(suv_out, true, params.lens_tca_b.xyz)).b);
    }
    raw = raw * vgain;
    // The pixel's place in the picture's own space (EXIF-oriented, uncropped, no user quarter-turns), for
    // the gradient masks. From the source coordinate before the lens moved it, so a gradient is where the
    // corrected picture shows it.
    G_POS = to_display(suv_out, i32(params.masks.z));
    var c = graded_color(raw, suv);
    let sharpen = sharpen_ratio(suv, raw);
    // Vignette shades the OUTPUT frame, not the original rectangle: crop into a
    // corner and the shading follows the new edges, which is what a vignette is
    // for. `t` is that frame; `uv` was the whole picture.
    c = vignette(c, t, params.curve_vig.y, params.curve_vig.z, params.curve_vig.w, params.vig_misc.x);

    c = display_encode(c);
    // The mask being edited, drawn red over the photo (#147): display only, never in the histogram.
    let overlay = overlay_alpha();
    let ostyle = overlay_style();
    let shown = overlay_which() > 0u && overlay_which() <= min(u32(params.masks.x), 16u);
    if (shown && (ostyle & 8u) != 0u && (ostyle & 4u) == 0u) {
        // a small selection (#855): everything away from it fades toward black, by the field the coverage readback made
        let dark = textureSampleLevel(fade_field, samp, clamp(t, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).r;
        c = c * (1.0 - dark);
    }
    if (shown && (ostyle & 4u) != 0u) {
        // the mask's alpha alone, as grey: the coverage readback (#855)
        return vec4<f32>(vec3<f32>(overlay), 1.0);
    }
    if (shown && (ostyle & 1u) != 0u) {
        // the heat map (#855): the photo under it a little greyer and darker, so the map's colours never compete with the subject's;
        // 0 % is clear, and the map is drawn at 45 % over the photo
        if ((ostyle & 2u) != 0u) {
            c = mix(vec3<f32>(luma(c)), c, 0.25) * 0.85;
        }
        c = mix(c, inferno(overlay), 0.45 * clamp(overlay * 4.0, 0.0, 1.0));
    } else if (overlay > 0.0) {
        c = mix(c, vec3<f32>(0.9, 0.1, 0.1), 0.55 * overlay);
    }
    if (overlay_band() > 0u) {
        // the Color Mixer's hover (#1081): where this colour is stays as it is, the rest is dimmed and a little greyer
        let bw = hsl_band_share_weights(G_HSL_IN);
        let k = clamp(bw[min(overlay_band(), 8u) - 1u], 0.0, 1.0);
        c = mix(mix(vec3<f32>(luma(c)), c, 0.4) * 0.2, c, k);
    }
    c = gradient_handles(c, G_POS);
    c = spot_guides(c, G_POS);
    // Sharpening changes brightness only, like Lightroom's, and in the encoded
    // values you see: the same amount added to each channel there, so colour
    // differences, colour noise included, aren't sharpened along with it. The
    // ratio is linear light, about its 1/2.2 power once encoded.
    // Where adding the same amount to every channel would push one past 0 or
    // 1 (a saturated or near-clipped colour), the colour is scaled to the new
    // brightness instead, capped so its brightest channel stays at 1: that
    // keeps the hue, where clipping each channel on its own would shift it,
    // and still lets a saturated colour darken and brighten.
    if (sharpen != 1.0) {
        c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
        let l = luma(c);
        let delta = l * (pow(sharpen, 1.0 / 2.2) - 1.0);
        let lo = min(c.r, min(c.g, c.b));
        let hi = max(c.r, max(c.g, c.b));
        if (lo + delta >= 0.0 && hi + delta <= 1.0) {
            c = c + vec3<f32>(delta);
        } else if (l > 1e-4) {
            c = c * min((l + delta) / l, 1.0 / max(hi, 1e-4));
        }
    }
    if (cropping) {
        c = crop_guides(c, t, crop);
    }
    c = zoom_outline(c, t, params.outline);
    return vec4<f32>(c, 1.0);
}

// Zoom trail: on a zoomed-out pane, mark the area the next level shows with a
// thin white border — and nothing else. The rest of the pane is deliberately
// NOT dimmed (JW 2026-08-23): the strip is how you watch the whole picture
// respond while you move a slider, so it must show the edit at full strength.
// `fwidth` keeps the line about a pixel wide at any pane size.
fn zoom_outline(c: vec3<f32>, t: vec2<f32>, r: vec4<f32>) -> vec3<f32> {
    if (r.z <= 0.0 || r.w <= 0.0) {
        return c;
    }
    let lo = r.xy;
    let hi = r.xy + r.zw;
    let w = fwidth(t) * 1.5;
    let on_edge = all(t >= lo - w) && all(t <= hi + w)
        && (abs(t.x - lo.x) < w.x || abs(t.x - hi.x) < w.x || abs(t.y - lo.y) < w.y || abs(t.y - hi.y) < w.y);
    return select(c, vec3<f32>(1.0), on_edge);
}

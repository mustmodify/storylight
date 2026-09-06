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
//
// Film grain is part of the picture, not of the screen: it is value noise on
// the working image's texel position (`texels` in fs_main, after the
// orientation swizzle), with a hashed value at the centre of each cell of 1 to
// 6 texels set by Grain size and a smooth blend between them. It pans, zooms
// and turns with the photo and is the same in every pane. At fit view one
// screen pixel covers several texels and shows the grain at its centre, so
// judge grain at 1:1 or zoomed in.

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
fn sample_raw(suv: vec2<f32>) -> vec3<f32> {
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

// PCG integer hash (O'Neill; Jarzynski and Olano's 32-bit variant): exact on
// integers, unlike fract(sin()) of a large float.
fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

// The grain value at a lattice point, in [-0.5, 0.5). `q` is a signed lattice
// coordinate bitcast to unsigned: the lattice starts at -1.
fn grain_hash(q: vec2<u32>) -> f32 {
    return f32(pcg(q.x + pcg(q.y))) / 4294967296.0 - 0.5;
}

// Film-like grain: strongest in the midtones. It belongs to the photo:
// `texels` is the position on the stored working image (fs_main's `texels`:
// the texture coordinate after the orientation swizzle, times the image
// size). So the grain pans, zooms and turns with the picture and is the same
// in every pane. It is value noise: a hashed value at the centre of every cell
// (cells of 1 texel at size 0 up to 6 at size 1), blended between the four
// centres around the pixel, bilinearly with a smoothstep on the fraction, so
// there are no square blocks. At size 0 the centre of a texel of a 1:1 picture
// is exactly on a lattice point: a fresh value per texel. The blend is divided
// by the root of the sum of its squared weights, so the standard deviation of
// the grain is that of one value at every position and size (a plain blend has
// half of it where four cells meet); the price is larger peaks: it reaches +-1
// where a single value stays within +-0.5, and about 6% of pixels pass +-0.5
// above size 0. At fit view a screen pixel covers several texels and shows the
// grain at its centre.
fn grain(c: vec3<f32>, texels: vec2<f32>, amount: f32, size: f32) -> vec3<f32> {
    if (amount < 0.001) {
        return c;
    }
    let cell = mix(1.0, 6.0, clamp(size, 0.0, 1.0));
    let p = texels / cell - 0.5;
    let i = floor(p);
    let s = smoothstep(vec2<f32>(0.0), vec2<f32>(1.0), p - i);
    let k = bitcast<vec2<u32>>(vec2<i32>(i));
    let blend = mix(
        mix(grain_hash(k), grain_hash(k + vec2<u32>(1u, 0u)), s.x),
        mix(grain_hash(k + vec2<u32>(0u, 1u)), grain_hash(k + vec2<u32>(1u, 1u)), s.x),
        s.y);
    // The four weights are the products of (1 - s.x, s.x) and (1 - s.y, s.y), so
    // the root of the sum of their squares is the product of the two roots.
    let wx = vec2<f32>(1.0 - s.x, s.x);
    let wy = vec2<f32>(1.0 - s.y, s.y);
    let n = blend / sqrt(dot(wx, wx) * dot(wy, wy));
    let l = luma(c);
    let weight = 4.0 * l * (1.0 - l);
    return max(c + n * amount * 0.25 * weight, vec3<f32>(0.0));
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

// A 5×7 pixel font for the zoom trail's size labels — just what a size needs:
// 0-9, then '×' (10) and space (11). Seven rows per glyph, top first, 5 bits
// per row with the leftmost pixel in bit 4. A font file and a text renderer
// would be a lot of machinery for twelve glyphs.
var<private> FONT: array<u32, 84> = array<u32, 84>(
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
);

fn label_code(i: u32) -> u32 {
    let word = select(u32(params.label.x), u32(params.label.y), i >= 6u);
    return (word >> (4u * (i % 6u))) & 15u;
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
    let row = FONT[min(label_code(gi), 11u) * 7u + cy];
    if (((row >> (4u - cx)) & 1u) == 1u) {
        return vec4<f32>(0.82, 0.82, 0.84, 1.0);
    }
    return bg;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let bg = vec4<f32>(0.055, 0.055, 0.062, 1.0);
    if (params.label.w > 0.5) {
        return label_band(in.pos.xy, bg);
    }
    let scale = params.ev_contrast.zw;

    // `tv` spans what this pane shows (`params.view`), letterboxed into it.
    let tv = (in.uv - vec2<f32>(0.5)) / scale + vec2<f32>(0.5);
    if (tv.x < 0.0 || tv.x > 1.0 || tv.y < 0.0 || tv.y > 1.0) {
        return bg;
    }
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

    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        // Outside the picture — only reachable with a straighten angle, and
        // only while cropping, since effective_crop keeps the sampled rect in.
        return select(bg, vec4<f32>(crop_guides(bg.rgb, t, crop), 1.0), cropping);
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
    let raw = sample_raw(suv);
    var c = graded_color(raw, suv);
    let sharpen = sharpen_ratio(suv, raw);
    // Vignette shades the OUTPUT frame, not the original rectangle: crop into a
    // corner and the shading follows the new edges, which is what a vignette is
    // for. `t` is that frame; `uv` was the whole picture.
    c = vignette(c, t, params.curve_vig.y, params.curve_vig.z, params.curve_vig.w, params.vig_grain.x);
    c = grain(c, texels, params.vig_grain.y, params.vig_grain.z);

    c = display_encode(c);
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

// Turns a band of rows of a non-raw image into linear light in the working
// image's mip 0. The band is uploaded as the file stored it, as integers (8 or
// 16 bits a channel), in a storage BUFFER, never a texture: an Intel UHD 630
// speckled pictures read from a freshly written 4-byte-a-pixel texture (#1158).
// It is decoded here: the same curve in f32 at either depth,
// where the texture hardware's own sRGB decode of an 8-bit texture is only as
// exact as the card makes it. Alpha is 0..1.

struct Band {
    row: u32,  // the working image's row that the band's first row lands on
    rows: u32, // rows in this band
    top: u32,  // the largest code: 255 or 65535; 0 means the codes are half floats of linear light (#545)
}

// The rows as they are in the file, tightly packed: one word a pixel at 8 bits (R in the low byte), two at 16 bits and half floats (R then G in the first).
@group(0) @binding(0) var<storage, read> src: array<u32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var<uniform> band: Band;

fn srgb_to_linear(c: f32) -> f32 {
    return select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
}

// The four codes of pixel `at` of the band.
fn codes(at: vec2<u32>) -> vec4<u32> {
    let i = at.y * textureDimensions(dst).x + at.x;
    if (band.top == 255u) {
        let v = src[i];
        return vec4<u32>(v & 255u, (v >> 8u) & 255u, (v >> 16u) & 255u, v >> 24u);
    }
    let lo = src[2u * i];
    let hi = src[2u * i + 1u];
    return vec4<u32>(lo & 0xffffu, lo >> 16u, hi & 0xffffu, hi >> 16u);
}

@compute @workgroup_size(16, 16, 1)
fn convert(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= textureDimensions(dst).x || gid.y >= band.rows) {
        return;
    }
    if (band.top == 0u) {
        // Half floats already linear in the working primaries (a Lightroom HDR DNG): the codes are their bits.
        let c = codes(gid.xy);
        let rg = unpack2x16float(c.r | (c.g << 16u));
        let ba = unpack2x16float(c.b | (c.a << 16u));
        textureStore(dst, vec2<u32>(gid.x, band.row + gid.y), vec4<f32>(rg, ba));
        return;
    }
    let p = vec4<f32>(codes(gid.xy)) / f32(band.top);
    let linear = vec4<f32>(srgb_to_linear(p.r), srgb_to_linear(p.g), srgb_to_linear(p.b), p.a);
    textureStore(dst, vec2<u32>(gid.x, band.row + gid.y), linear);
}

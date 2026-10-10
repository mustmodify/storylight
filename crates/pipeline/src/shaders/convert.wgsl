// Turns a band of rows of a non-raw image into linear light in the working
// image's mip 0. The band is uploaded as the file stored it, as integers (8 or
// 16 bits a channel), and decoded here: the same curve in f32 at either depth,
// where the texture hardware's own sRGB decode of an 8-bit texture is only as
// exact as the card makes it. Alpha is 0..1.

struct Band {
    row: u32,  // the working image's row that the band's first row lands on
    rows: u32, // rows in this band
    top: u32,  // the largest code: 255 or 65535; 0 means the codes are half floats of linear light (#545)
}

@group(0) @binding(0) var src: texture_2d<u32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var<uniform> band: Band;

fn srgb_to_linear(c: f32) -> f32 {
    return select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
}

@compute @workgroup_size(16, 16, 1)
fn convert(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= textureDimensions(dst).x || gid.y >= band.rows) {
        return;
    }
    if (band.top == 0u) {
        // Half floats already linear in the working primaries (a Lightroom HDR DNG): the codes are their bits.
        let c = textureLoad(src, gid.xy, 0);
        let rg = unpack2x16float(c.r | (c.g << 16u));
        let ba = unpack2x16float(c.b | (c.a << 16u));
        textureStore(dst, vec2<u32>(gid.x, band.row + gid.y), vec4<f32>(rg, ba));
        return;
    }
    let p = vec4<f32>(textureLoad(src, gid.xy, 0)) / f32(band.top);
    let linear = vec4<f32>(srgb_to_linear(p.r), srgb_to_linear(p.g), srgb_to_linear(p.b), p.a);
    textureStore(dst, vec2<u32>(gid.x, band.row + gid.y), linear);
}

// Puts a band of rows of an 8-bit RGBA picture, sent up in a storage buffer, into the texture the display shader blits: the first
// picture of an open (Viewport::load_preview). A buffer and not a copy into an 8-bit texture: an Intel UHD 630 speckled those (#1158).

struct Band {
    row: u32,  // the texture's row that the band's first row lands on
    rows: u32, // rows in this band
}

@group(0) @binding(0) var<storage, read> src: array<u32>; // one word a pixel, R in the low byte
@group(0) @binding(1) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var<uniform> band: Band;

@compute @workgroup_size(16, 16, 1)
fn preview(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = textureDimensions(dst).x;
    if (gid.x >= w || gid.y >= band.rows) {
        return;
    }
    textureStore(dst, vec2<u32>(gid.x, band.row + gid.y), unpack4x8unorm(src[gid.y * w + gid.x]));
}

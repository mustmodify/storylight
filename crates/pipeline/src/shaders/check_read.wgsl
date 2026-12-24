// The load check's readback (load_check.rs, #1158): a band of rows of a texture, read by a shader as the app reads it (a copy
// could take another path through the driver and hide the fault), packed as four half floats a pixel.

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> out: array<u32>;
@group(0) @binding(2) var<uniform> band: vec4<u32>; // x: first row, y: rows

@compute @workgroup_size(16, 16, 1)
fn read(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = textureDimensions(src).x;
    if (gid.x >= w || gid.y >= band.y) {
        return;
    }
    let c = textureLoad(src, vec2<u32>(gid.x, band.x + gid.y), 0);
    let i = 2u * (gid.y * w + gid.x);
    out[i] = pack2x16float(c.rg);
    out[i + 1u] = pack2x16float(c.ba);
}

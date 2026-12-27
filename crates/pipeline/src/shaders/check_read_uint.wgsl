// The load check's readback of an integer texture (load_check.rs, #1161): as check_read.wgsl, four u32 a pixel.

@group(0) @binding(0) var src: texture_2d<u32>;
@group(0) @binding(1) var<storage, read_write> out: array<u32>;
@group(0) @binding(2) var<uniform> band: vec4<u32>; // x: first row, y: rows

@compute @workgroup_size(16, 16, 1)
fn read(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = textureDimensions(src).x;
    if (gid.x >= w || gid.y >= band.y) {
        return;
    }
    let c = textureLoad(src, vec2<u32>(gid.x, band.x + gid.y), 0);
    let i = 4u * (gid.y * w + gid.x);
    out[i] = c.r;
    out[i + 1u] = c.g;
    out[i + 2u] = c.b;
    out[i + 3u] = c.a;
}

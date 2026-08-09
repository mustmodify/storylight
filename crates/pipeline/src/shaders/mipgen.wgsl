// Box-downsample one mip level into the next. Run once per level after the
// demosaic writes mip 0, building a real blur pyramid for Texture/Clarity/
// Dehaze to sample from (via textureSampleLevel with linear mip filtering) —
// a genuine neighbour-pixel blur, not a per-pixel approximation.

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(16, 16, 1)
fn mipgen_cs(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_dims = textureDimensions(dst);
    if (gid.x >= dst_dims.x || gid.y >= dst_dims.y) {
        return;
    }
    let src_dims = textureDimensions(src);
    let sx = gid.x * 2u;
    let sy = gid.y * 2u;
    let x1 = min(sx + 1u, src_dims.x - 1u);
    let y1 = min(sy + 1u, src_dims.y - 1u);
    let a = textureLoad(src, vec2<u32>(sx, sy), 0);
    let b = textureLoad(src, vec2<u32>(x1, sy), 0);
    let c = textureLoad(src, vec2<u32>(sx, y1), 0);
    let d = textureLoad(src, vec2<u32>(x1, y1), 0);
    textureStore(dst, vec2<i32>(gid.xy), (a + b + c + d) * 0.25);
}

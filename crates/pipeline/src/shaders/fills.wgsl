// Remove's fills (#913): blend a rendered fill patch over the pixels it covers. `orig` holds those pixels as they were (a copy of
// the rectangle), `fill` the patch (rgb linear, alpha = how much of it), `out` is the image the result goes into at `origin`.
@group(0) @binding(0) var orig: texture_2d<f32>;
@group(0) @binding(1) var fill: texture_2d<f32>;
@group(0) @binding(2) var out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var<uniform> origin: vec4<u32>;

@compute @workgroup_size(8, 8, 1)
fn fills_blend_cs(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(fill);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let o = textureLoad(orig, vec2<i32>(id.xy), 0);
    let f = textureLoad(fill, vec2<i32>(id.xy), 0);
    textureStore(out, vec2<i32>(id.xy + origin.xy), vec4<f32>(mix(o.rgb, f.rgb, clamp(f.a, 0.0, 1.0)), o.a));
}

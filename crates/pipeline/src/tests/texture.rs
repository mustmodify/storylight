//! Texture's two sides (#799): the positive side is exactly what it was, the negative side smooths instead of turning the detail around.

const SHADER: &str = include_str!("../shaders/pipeline_common.wgsl");

/// A `const NAME = value;` of the shader as a number.
pub(super) fn constant(name: &str) -> f32 {
    let key = format!("const {name} = ");
    let at = SHADER.find(&key).unwrap_or_else(|| panic!("no {name} in the shader")) + key.len();
    SHADER[at..].split(';').next().unwrap().trim().parse().unwrap()
}

/// Positive Texture is the old line and the old numbers, byte for byte (the renders at +100 and 0 were also hashed before and after: 12 of 12
/// identical, tools/lr-calibration/texture_results.txt). A change to it is a look change that needs JW's answer on how strong Texture should be.
#[test]
fn positive_texture_is_exactly_what_it_was() {
    assert_eq!(constant("TEXTURE_GAIN"), 2.0, "JW asked for more (#489): the positive gain is his to change");
    assert_eq!(constant("LOD_TEXTURE"), 2.0);
    let flat: String = SHADER.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat.contains("if (texture_amt > 0.001) { let r = local_contrast_ratio(raw_luma, suv, LOD_TEXTURE); col = col * pow(r, clamp(texture_amt, -1.0, 1.0) * TEXTURE_GAIN); }"),
        "the positive branch is the old expression"
    );
}

/// The negative side keeps the order of the pixels around their blur (a gain under 1 smooths; at 2 the old arithmetic turned the detail round,
/// so a brighter pixel came out darker than a dimmer one beside it) and takes out part of the contrast at every scale, never all of it.
#[test]
fn negative_texture_smooths_and_does_not_turn_the_detail_round() {
    let gain = constant("TEXTURE_NEG_GAIN");
    assert!(gain > 0.0 && gain < 1.0, "a gain of 1 would be the blur itself, above it the detail turns round: {gain}");
    let out = |p: f32, b: f32, g: f32| p * (((p + 0.003) / (b + 0.003)).clamp(0.2, 5.0)).powf(-g);
    let blur = 0.18f32;
    let (dim, bright) = (0.10f32, 0.30f32);
    // new: still ordered, and closer together than before
    let (d, br) = (out(dim, blur, gain), out(bright, blur, gain));
    assert!(br > d, "order kept: {d} < {br}");
    assert!(br - d < bright - dim, "less contrast: {} against {}", br - d, bright - dim);
    assert!(br - d > 0.5 * (bright - dim), "not flattened: {} against {}", br - d, bright - dim);
    // the old gain of 2 at the old level did the opposite
    let (od, ob) = (out(dim, blur, 2.0), out(bright, blur, 2.0));
    assert!(ob < od, "the old negative side turned the detail round: {od} vs {ob}");
    // the blur it reads is coarser than the positive side's
    assert!(constant("LOD_TEXTURE_NEG") > constant("LOD_TEXTURE"));
}

//! Texture's two sides: the negative side smooths instead of turning the detail around (#799); the positive side is Lightroom's strength at +100 and
//! reaches the old strength at +500 (#823, #799).

const SHADER: &str = include_str!("../shaders/pipeline_common.wgsl");

/// A `const NAME = value;` of the shader as a number.
pub(super) fn constant(name: &str) -> f32 {
    let key = format!("const {name} = ");
    let at = SHADER.find(&key).unwrap_or_else(|| panic!("no {name} in the shader")) + key.len();
    SHADER[at..].split(';').next().unwrap().trim().parse().unwrap()
}

/// Texture's gain at an amount, as the shader's `texture_gain` computes it (the slider's value over 100): TEXTURE_GAIN at +100, the old strength
/// (TEXTURE_GAIN_TOP) at TEXTURE_MAX, a straight line between, and nothing past the top.
pub(super) fn gain_at(amount: f32) -> f32 {
    let (g, top, max) = (constant("TEXTURE_GAIN"), constant("TEXTURE_GAIN_TOP"), constant("TEXTURE_MAX"));
    let a = amount.clamp(0.0, max);
    if a > 1.0 { g + (top - g) * (a - 1.0) / (max - 1.0) } else { g * a }
}

/// +100 is Lightroom's +100 and +500 is what Storylight's +100 was (#823, #799). The numbers are measured: TEXTURE_GAIN against Lightroom's exports at
/// the same scale (tools/lr-calibration/texture_results.txt), TEXTURE_GAIN_TOP is the old TEXTURE_GAIN of 2.0. A change to either is a look
/// change that needs JW's answer on how strong Texture should be.
#[test]
fn texture_plus_100_is_lightroom_s_and_the_top_is_the_old_strength() {
    assert_eq!(constant("TEXTURE_GAIN_TOP"), 2.0, "the top reproduces what +100 drew before: JW decides if it moves");
    assert_eq!(constant("TEXTURE_MAX"), crate::TEXTURE_MAX, "the shader's top and the Rust constant are one number");
    assert_eq!(constant("LOD_TEXTURE"), 2.0);
    assert!(constant("TEXTURE_GAIN") > 0.0 && constant("TEXTURE_GAIN") < constant("TEXTURE_GAIN_TOP"));
    assert!((gain_at(1.0) - constant("TEXTURE_GAIN")).abs() < 1e-6, "+100 reads TEXTURE_GAIN");
    assert!((gain_at(crate::TEXTURE_MAX) - 2.0).abs() < 1e-5, "+500 is the old +100: {}", gain_at(crate::TEXTURE_MAX));
    assert_eq!(crate::TEXTURE_MAX, 5.0, "the slider goes to +500 (JW 159)");
    // continuous across +100, rising all the way, and flat past the top
    assert!((gain_at(1.0001) - gain_at(0.9999)).abs() < 1e-3, "no jump at +100");
    let mut last = 0.0;
    for i in 1..=200 {
        let g = gain_at(i as f32 / 100.0);
        assert!(g > last, "the gain rises at +{i}: {g} after {last}");
        last = g;
    }
    assert_eq!(gain_at(7.0), gain_at(crate::TEXTURE_MAX), "nothing past +500");
    // the shader calls it, and the positive branch is only that call
    let flat: String = SHADER.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        flat.contains("if (texture_amt > 0.001) { let r = local_contrast_ratio(raw_luma, suv, LOD_TEXTURE); col = col * pow(r, texture_gain(texture_amt)); }"),
        "the positive branch uses texture_gain"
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

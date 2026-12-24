//! Art filters (#1144): fixed recipes laid over the photo's own edit, never written into it (docs/design/art-filters-plan.md).
//!
//! The edit keeps `art_filter: { id, strength }`; [`composed`] is the one place the recipe meets the sliders, and `apply_edit` draws
//! what it returns. A recipe that has shipped is never changed (the edit holds only its id): a retune is a new id, and the old one stays.

use std::borrow::Cow;

use crate::DevelopEdit;

/// The filter a photo has on.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub(crate) struct ArtFilterEdit {
    pub id: String,
    /// 0..100.
    pub strength: f32,
}

/// Read the edit's field: the strength is held to 0..100, and strength 0 is no filter.
pub(crate) fn read<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ArtFilterEdit>, D::Error> {
    let filter = <Option<ArtFilterEdit> as serde::Deserialize>::deserialize(d)?;
    Ok(filter.map(|f| ArtFilterEdit { strength: f.strength.clamp(0.0, 100.0), ..f }).filter(|f| f.strength > 0.0 && !f.id.is_empty()))
}

pub(crate) struct ArtFilter {
    pub id: &'static str,
    pub name: &'static str,
    pub words: &'static str,
    /// Develop settings in the sliders' own units.
    pub values: &'static [(&'static str, f32)],
}

const fn filter(id: &'static str, name: &'static str, words: &'static str, values: &'static [(&'static str, f32)]) -> ArtFilter {
    ArtFilter { id, name, words, values }
}

/// In the order the screen shows them (#1146). Pinned by `the_shipped_numbers_stay` (JW 374: all 25 as they are).
pub(crate) const ALL: &[ArtFilter] = &[
    filter("clean", "Clean", "A small lift, nothing you'd call a style", &[("exposure", 0.25), ("contrast", 10.0), ("shadows", 14.0), ("blacks", -6.0), ("vibrance", 12.0), ("clarity", 8.0)]),
    filter("bright", "Bright", "Light and airy, shadows open", &[("exposure", 0.8), ("contrast", -10.0), ("shadows", 40.0), ("whites", 15.0), ("vibrance", 8.0)]),
    filter("punchy", "Punchy", "Strong contrast, rich colour", &[("contrast", 35.0), ("blacks", -12.0), ("vibrance", 25.0), ("saturation", 10.0)]),
    filter("bold", "Bold", "Very saturated, deep shadows, dark edges", &[("contrast", 30.0), ("shadows", -20.0), ("saturation", 30.0), ("clarity", 20.0), ("vignette_amount", -40.0)]),
    filter("flat", "Flat", "Low contrast, everything in the middle", &[("exposure", -0.15), ("contrast", -65.0), ("highlights", -60.0), ("shadows", 55.0), ("curve_lights", -20.0), ("curve_darks", 20.0)]),
    filter("matte", "Matte", "Blacks lifted to grey, colour down", &[("exposure", -0.2), ("contrast", -10.0), ("blacks", 85.0), ("curve_shadows", 70.0), ("curve_highlights", -30.0), ("saturation", -22.0)]),
    filter("washed", "Washed out", "Pale, faded, almost no black", &[("exposure", 0.8), ("contrast", -45.0), ("blacks", 90.0), ("curve_shadows", 60.0), ("saturation", -55.0)]),
    filter("pastel", "Pastel", "Light, soft, gentle colour", &[("exposure", 0.55), ("contrast", -35.0), ("shadows", 35.0), ("vibrance", 20.0), ("clarity", -30.0), ("grading_highlights_hue", 340.0), ("grading_highlights_sat", 18.0), ("grading_shadows_hue", 210.0), ("grading_shadows_sat", 30.0)]),
    filter("honey", "Honey", "Unmistakably gold", &[("temp", 35.0), ("tint", 6.0), ("grading_midtones_hue", 45.0), ("grading_midtones_sat", 30.0), ("grading_highlights_hue", 50.0), ("grading_highlights_sat", 30.0)]),
    filter("sunset", "Sunset", "Orange highlights, plum shadows", &[("grading_highlights_hue", 28.0), ("grading_highlights_sat", 55.0), ("grading_shadows_hue", 300.0), ("grading_shadows_sat", 40.0)]),
    filter("toasted", "Toasted", "Burnt orange middle, dark purple edges", &[("contrast", 15.0), ("grading_midtones_hue", 25.0), ("grading_midtones_sat", 45.0), ("grading_shadows_hue", 285.0), ("grading_shadows_sat", 35.0), ("vignette_amount", -45.0)]),
    filter("icy", "Icy", "Pale blue, bright", &[("exposure", 0.35), ("temp", -35.0), ("saturation", -15.0), ("grading_highlights_hue", 205.0), ("grading_highlights_sat", 25.0), ("grading_midtones_hue", 210.0), ("grading_midtones_sat", 20.0)]),
    filter("deep_blue", "Deep blue", "Dark and blue, dusk", &[("exposure", -0.6), ("contrast", 12.0), ("temp", -45.0), ("grading_shadows_hue", 228.0), ("grading_shadows_sat", 50.0), ("grading_midtones_hue", 220.0), ("grading_midtones_sat", 30.0)]),
    filter("black_white", "Black and white", "Plain, full range", &[("saturation", -100.0), ("contrast", 8.0)]),
    filter("silver", "Silver", "Soft black and white, lifted greys", &[("saturation", -100.0), ("contrast", -18.0), ("blacks", 30.0), ("curve_shadows", 25.0)]),
    filter("noir", "Noir", "Hard black and white, crushed blacks, dark edges", &[("saturation", -100.0), ("contrast", 45.0), ("blacks", -40.0), ("clarity", 25.0), ("vignette_amount", -50.0)]),
    filter("sepia", "Sepia", "Brown-toned black and white", &[("saturation", -100.0), ("grading_global_hue", 34.0), ("grading_global_sat", 35.0)]),
    filter("old_print", "Old print", "Faded, yellowed, brown edges", &[("contrast", -15.0), ("saturation", -35.0), ("curve_shadows", 30.0), ("grading_highlights_hue", 52.0), ("grading_highlights_sat", 35.0), ("grading_shadows_hue", 30.0), ("grading_shadows_sat", 25.0), ("vignette_amount", -35.0)]),
    filter("seventies", "Seventies", "Pink wash, faded blacks", &[("blacks", 35.0), ("curve_shadows", 25.0), ("saturation", -10.0), ("grading_global_hue", 345.0), ("grading_global_sat", 22.0), ("grading_highlights_hue", 355.0), ("grading_highlights_sat", 25.0)]),
    filter("cross", "Cross-processed", "Green-yellow highlights, blue shadows, hard contrast", &[("contrast", 35.0), ("grading_highlights_hue", 75.0), ("grading_highlights_sat", 45.0), ("grading_shadows_hue", 225.0), ("grading_shadows_sat", 45.0), ("hsl_hue_green", -20.0), ("hsl_sat_yellow", 20.0)]),
    filter("teal_orange", "Teal and orange", "The film look, pushed further", &[("contrast", 18.0), ("grading_shadows_hue", 190.0), ("grading_shadows_sat", 50.0), ("grading_highlights_hue", 32.0), ("grading_highlights_sat", 40.0), ("hsl_sat_orange", 20.0), ("hsl_hue_blue", -35.0), ("hsl_sat_green", -30.0)]),
    filter("gritty", "Gritty", "Rough: clarity high, colour drained, dark edges", &[("clarity", 60.0), ("texture", 40.0), ("contrast", 20.0), ("saturation", -55.0), ("vignette_amount", -35.0)]),
    filter("smoky", "Smoky", "Violet-brown, low colour, heavy dark edges", &[("saturation", -45.0), ("contrast", -10.0), ("grading_global_hue", 320.0), ("grading_global_sat", 18.0), ("grading_shadows_hue", 270.0), ("grading_shadows_sat", 30.0), ("vignette_amount", -60.0)]),
    // two built-in vibes of the old set, a little stronger (Muted greens and Warm skin were too close to No filter) (#1146)
    filter("autumn", "Autumn", "Greens turned toward gold, richer oranges, a warm shadow", &[("temp", 9.0), ("contrast", 8.0), ("vibrance", 8.0), ("hsl_hue_green", -55.0), ("hsl_sat_green", -20.0), ("hsl_sat_orange", 28.0), ("hsl_sat_yellow", 18.0), ("hsl_lum_orange", 8.0), ("grading_shadows_hue", 25.0), ("grading_shadows_sat", 18.0)]),
    filter("winter", "Winter", "Cool and quiet: warm colours drained, a blue cast", &[("temp", -16.0), ("contrast", 4.0), ("exposure", 0.1), ("hsl_sat_orange", -30.0), ("hsl_sat_yellow", -45.0), ("hsl_sat_green", -55.0), ("hsl_lum_blue", 8.0), ("grading_highlights_hue", 210.0), ("grading_highlights_sat", 18.0), ("grading_shadows_hue", 235.0), ("grading_shadows_sat", 18.0)]),
];

pub(crate) fn find(id: &str) -> Option<&'static ArtFilter> {
    ALL.iter().find(|f| f.id == id)
}

const WHEELS: [&str; 4] = ["shadows", "midtones", "highlights", "global"];

/// The setting a recipe key names.
fn slot<'a>(e: &'a mut DevelopEdit, key: &str) -> Option<&'a mut f32> {
    Some(match key {
        "exposure" => &mut e.exposure,
        "contrast" => &mut e.contrast,
        "temp" => &mut e.temp,
        "tint" => &mut e.tint,
        "highlights" => &mut e.highlights,
        "shadows" => &mut e.shadows,
        "whites" => &mut e.whites,
        "blacks" => &mut e.blacks,
        "texture" => &mut e.texture,
        "clarity" => &mut e.clarity,
        "dehaze" => &mut e.dehaze,
        "vibrance" => &mut e.vibrance,
        "saturation" => &mut e.saturation,
        "curve_highlights" => &mut e.curve_highlights,
        "curve_lights" => &mut e.curve_lights,
        "curve_darks" => &mut e.curve_darks,
        "curve_shadows" => &mut e.curve_shadows,
        "vignette_amount" => &mut e.vignette_amount,
        "vignette_midpoint" => &mut e.vignette_midpoint,
        "vignette_feather" => &mut e.vignette_feather,
        "vignette_roundness" => &mut e.vignette_roundness,
        "hsl_hue_red" => &mut e.hsl_hue_red,
        "hsl_hue_orange" => &mut e.hsl_hue_orange,
        "hsl_hue_yellow" => &mut e.hsl_hue_yellow,
        "hsl_hue_green" => &mut e.hsl_hue_green,
        "hsl_hue_aqua" => &mut e.hsl_hue_aqua,
        "hsl_hue_blue" => &mut e.hsl_hue_blue,
        "hsl_hue_purple" => &mut e.hsl_hue_purple,
        "hsl_hue_magenta" => &mut e.hsl_hue_magenta,
        "hsl_sat_red" => &mut e.hsl_sat_red,
        "hsl_sat_orange" => &mut e.hsl_sat_orange,
        "hsl_sat_yellow" => &mut e.hsl_sat_yellow,
        "hsl_sat_green" => &mut e.hsl_sat_green,
        "hsl_sat_aqua" => &mut e.hsl_sat_aqua,
        "hsl_sat_blue" => &mut e.hsl_sat_blue,
        "hsl_sat_purple" => &mut e.hsl_sat_purple,
        "hsl_sat_magenta" => &mut e.hsl_sat_magenta,
        "hsl_lum_red" => &mut e.hsl_lum_red,
        "hsl_lum_orange" => &mut e.hsl_lum_orange,
        "hsl_lum_yellow" => &mut e.hsl_lum_yellow,
        "hsl_lum_green" => &mut e.hsl_lum_green,
        "hsl_lum_aqua" => &mut e.hsl_lum_aqua,
        "hsl_lum_blue" => &mut e.hsl_lum_blue,
        "hsl_lum_purple" => &mut e.hsl_lum_purple,
        "hsl_lum_magenta" => &mut e.hsl_lum_magenta,
        "grading_shadows_lum" => &mut e.grading_shadows_lum,
        "grading_midtones_lum" => &mut e.grading_midtones_lum,
        "grading_highlights_lum" => &mut e.grading_highlights_lum,
        "grading_global_lum" => &mut e.grading_global_lum,
        "grading_balance" => &mut e.grading_balance,
        _ => return None,
    })
}

/// A grading wheel's (hue, saturation).
fn wheel<'a>(e: &'a mut DevelopEdit, name: &str) -> (&'a mut f32, &'a mut f32) {
    match name {
        "shadows" => (&mut e.grading_shadows_hue, &mut e.grading_shadows_sat),
        "midtones" => (&mut e.grading_midtones_hue, &mut e.grading_midtones_sat),
        "highlights" => (&mut e.grading_highlights_hue, &mut e.grading_highlights_sat),
        _ => (&mut e.grading_global_hue, &mut e.grading_global_sat),
    }
}

/// Two tints added as vectors on the colour circle.
fn add_tints((hue_a, sat_a): (f32, f32), (hue_b, sat_b): (f32, f32)) -> (f32, f32) {
    let (a, b) = (hue_a.to_radians(), hue_b.to_radians());
    let (x, y) = (sat_a * a.cos() + sat_b * b.cos(), sat_a * a.sin() + sat_b * b.sin());
    let sat = x.hypot(y).min(100.0);
    (if sat < 0.01 { 0.0 } else { y.atan2(x).to_degrees().rem_euclid(360.0) }, sat)
}

/// The edit as it is drawn: the photo's own settings with its filter's recipe on top. A filter this version does not know
/// (a sidecar from a newer one) draws nothing.
pub(crate) fn composed(edit: &DevelopEdit) -> Cow<'_, DevelopEdit> {
    let Some(on) = edit.art_filter.as_ref() else {
        return Cow::Borrowed(edit);
    };
    let Some(recipe) = find(&on.id) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| crate::applog::warn("artfilter", &format!("this version has no art filter \"{}\": such photos show without it, and keep it", on.id)));
        return Cow::Borrowed(edit);
    };
    let strength = on.strength / 100.0;
    let mut out = edit.clone();
    out.art_filter = None;
    let no_vignette = edit.vignette_amount == 0.0;
    let no_grading = [edit.grading_shadows_sat, edit.grading_midtones_sat, edit.grading_highlights_sat, edit.grading_global_sat, edit.grading_shadows_lum, edit.grading_midtones_lum, edit.grading_highlights_lum, edit.grading_global_lum]
        .iter()
        .all(|x| *x == 0.0);
    let value = |key: &str| recipe.values.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    for &(key, v) in recipe.values {
        match key {
            // read below: a wheel as a pair, and the shape of a vignette or of the grading only when the photo has none
            k if k.starts_with("grading_") && (k.ends_with("_hue") || k.ends_with("_sat")) => {}
            "vignette_midpoint" | "vignette_feather" | "vignette_roundness" | "grading_balance" => {}
            // multiplied, so that -100 is grey whatever the photo had
            "saturation" => out.saturation = (((1.0 + edit.saturation / 100.0) * (1.0 + strength * v / 100.0) - 1.0) * 100.0).clamp(-100.0, 100.0),
            _ => {
                let (lo, hi) = match key {
                    "exposure" => (-5.0, 5.0),
                    "texture" => (-100.0, 500.0),
                    _ => (-100.0, 100.0),
                };
                if let Some(x) = slot(&mut out, key) {
                    *x = (*x + strength * v).clamp(lo, hi);
                }
            }
        }
    }
    // a black-and-white filter: the colour the photo would add of its own (its wheels, a mask's Saturation) goes as the filter comes in
    if value("saturation") == Some(-100.0) {
        for name in WHEELS {
            *wheel(&mut out, name).1 *= 1.0 - strength;
        }
        for m in &mut out.masks {
            if m.local.saturation > 0.0 {
                m.local.saturation *= 1.0 - strength;
            }
        }
    }
    for name in WHEELS {
        let (Some(hue), Some(sat)) = (value(&format!("grading_{name}_hue")), value(&format!("grading_{name}_sat"))) else { continue };
        let (own_hue, own_sat) = wheel(&mut out, name);
        (*own_hue, *own_sat) = add_tints((*own_hue, *own_sat), (hue, sat * strength));
    }
    if no_vignette && value("vignette_amount").is_some() {
        // Lightroom's defaults, as the sliders have them (a `DevelopEdit` built in Rust holds 0, a hard edge)
        out.vignette_midpoint = value("vignette_midpoint").unwrap_or(50.0);
        out.vignette_feather = value("vignette_feather").unwrap_or(50.0);
        out.vignette_roundness = value("vignette_roundness").unwrap_or(0.0);
    }
    if let (true, Some(balance)) = (no_grading, value("grading_balance")) {
        out.grading_balance = balance;
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn edit(v: Value) -> DevelopEdit {
        serde_json::from_value(v).unwrap()
    }
    fn drawn(v: Value) -> Value {
        serde_json::to_value(composed(&edit(v)).into_owned()).unwrap()
    }
    fn n(v: &Value, k: &str) -> f64 {
        (v[k].as_f64().unwrap() * 100.0).round() / 100.0
    }

    #[test]
    fn a_filter_goes_on_top_of_the_photos_own_sliders_at_its_strength() {
        let own = json!({ "exposure": 1.0, "temp": -10.0, "art_filter": { "id": "honey", "strength": 50 } });
        let d = drawn(own.clone());
        assert_eq!((n(&d, "exposure"), n(&d, "temp"), n(&d, "tint")), (1.0, 7.5, 3.0), "the photo's own Exposure stays, and half of Honey's Temp is added");
        assert_eq!((n(&d, "grading_midtones_sat"), n(&d, "grading_midtones_hue")), (15.0, 45.0));
        assert_eq!(n(&serde_json::to_value(edit(own)).unwrap(), "temp"), -10.0, "the stored sliders are never written");
    }

    #[test]
    fn a_second_filter_replaces_the_first_and_no_filter_is_the_photos_own_edit() {
        let own = json!({ "contrast": 20.0, "vibrance": 10.0 });
        let mut with = own.clone();
        with["art_filter"] = json!({ "id": "punchy", "strength": 100 });
        assert_eq!(n(&drawn(with.clone()), "contrast"), 55.0);
        with["art_filter"] = json!({ "id": "noir", "strength": 100 });
        assert_eq!((n(&drawn(with.clone()), "contrast"), n(&drawn(with.clone()), "vibrance")), (65.0, 10.0), "Noir as if it had been picked first");
        with["art_filter"] = Value::Null;
        assert_eq!(drawn(with), drawn(own));
    }

    #[test]
    fn black_and_white_is_grey_whatever_saturation_the_photo_had() {
        assert_eq!(n(&drawn(json!({ "saturation": 80.0, "art_filter": { "id": "black_white", "strength": 100 } })), "saturation"), -100.0);
    }

    #[test]
    fn a_black_and_white_filter_fades_the_tints_the_photo_adds_of_its_own() {
        let own = |id: &str, strength: f32| {
            drawn(json!({ "grading_shadows_hue": 40.0, "grading_shadows_sat": 80.0,
                "masks": [{ "id": "m", "components": [{ "kind": "luminance", "lo": 50 }], "local": { "saturation": 60, "exposure": 1 } }],
                "art_filter": { "id": id, "strength": strength } }))
        };
        let full = own("black_white", 100.0);
        assert_eq!((n(&full, "grading_shadows_sat"), n(&full["masks"][0]["local"], "saturation"), n(&full["masks"][0]["local"], "exposure")), (0.0, 0.0, 1.0));
        assert_eq!(n(&own("black_white", 25.0), "grading_shadows_sat"), 60.0, "faded by the strength");
        // Sepia: the photo's own tint goes, the filter's brown is what tones it
        let sepia = own("sepia", 100.0);
        assert_eq!((n(&sepia, "grading_shadows_sat"), n(&sepia, "grading_global_sat")), (0.0, 35.0));
        assert_eq!(n(&own("punchy", 100.0), "grading_shadows_sat"), 80.0, "a colour filter keeps the photo's own");
    }

    #[test]
    fn a_filters_tint_adds_to_the_photos_own_wheel() {
        // Sunset's plum shadows (300, 40) on top of the photo's own at 120: opposite, so they cancel down to the difference
        let d = drawn(json!({ "grading_shadows_hue": 120.0, "grading_shadows_sat": 50.0, "art_filter": { "id": "sunset", "strength": 100 } }));
        assert_eq!((n(&d, "grading_shadows_hue"), n(&d, "grading_shadows_sat")), (120.0, 10.0));
    }

    #[test]
    fn the_shape_of_a_vignette_the_photo_has_is_its_own() {
        let d = drawn(json!({ "vignette_amount": -20.0, "vignette_midpoint": 20.0, "art_filter": { "id": "noir", "strength": 100 } }));
        assert_eq!((n(&d, "vignette_amount"), n(&d, "vignette_midpoint")), (-70.0, 20.0));
    }

    /// A vignette with no shape of its own is Lightroom's soft one: an edit built without the sliders holds 0 there, which draws a hard-edged patch.
    #[test]
    fn a_filters_vignette_is_soft_on_a_photo_without_one() {
        for own in [json!({ "art_filter": { "id": "noir", "strength": 100 } }), json!({ "vignette_midpoint": 50, "vignette_feather": 50, "art_filter": { "id": "noir", "strength": 100 } })] {
            let d = drawn(own);
            assert_eq!((n(&d, "vignette_midpoint"), n(&d, "vignette_feather"), n(&d, "vignette_roundness")), (50.0, 50.0, 0.0));
        }
    }

    #[test]
    fn strength_zero_is_stored_as_no_filter_and_an_unknown_one_is_kept_but_draws_nothing() {
        assert!(edit(json!({ "art_filter": { "id": "honey", "strength": 0 } })).art_filter.is_none());
        assert_eq!(edit(json!({ "art_filter": { "id": "honey", "strength": 400 } })).art_filter.unwrap().strength, 100.0);
        let newer = edit(json!({ "exposure": 1.0, "art_filter": { "id": "from_a_newer_version", "strength": 100 } }));
        assert_eq!(composed(&newer).art_filter.as_ref().unwrap().id, "from_a_newer_version");
        assert_eq!(composed(&newer).exposure, 1.0);
    }

    #[test]
    fn every_recipe_names_real_settings_and_has_its_own_id() {
        let known = crate::commands::develop::normalize(&Value::Null);
        let mut ids = std::collections::HashSet::new();
        for f in ALL {
            assert!(ids.insert(f.id), "{} twice", f.id);
            for (k, _) in f.values {
                assert!(known.contains_key(*k), "{}: {k} is not a Develop setting", f.id);
                let mut e = DevelopEdit::default();
                let paired = k.starts_with("grading_") && (k.ends_with("_hue") || k.ends_with("_sat"));
                assert!(paired || slot(&mut e, k).is_some(), "{}: {k} would be ignored", f.id);
            }
        }
        assert_eq!(ALL.len(), 25);
    }

    /// The numbers 1.1 ships. An edit holds only the id, so a changed number would redraw photos already wearing the filter:
    /// a retune is a new id with a new row here, and the old row stays.
    const SHIPPED: &[(&str, &str)] = &[
        ("clean", "dfcfb04d9213ba1d"),
        ("bright", "7b7242eec643bd50"),
        ("punchy", "7963424355039d1d"),
        ("bold", "8c84ef47c1b6ff91"),
        ("flat", "b244752963a16f49"),
        ("matte", "32dff344ffb4fb55"),
        ("washed", "81b4ba2106d852db"),
        ("pastel", "4df82ced4da0ecfb"),
        ("honey", "597c58bb206b0ddc"),
        ("sunset", "3647e568e0757582"),
        ("toasted", "dd5fd87828226781"),
        ("icy", "d6950a6d05994c28"),
        ("deep_blue", "e51aca29cc512da4"),
        ("black_white", "57a5f03b6a2d3e21"),
        ("silver", "fd629f9e1cc413b7"),
        ("noir", "cdfd401ab54dc7ea"),
        ("sepia", "0ac61b164841f68f"),
        ("old_print", "bbef504f1f52131a"),
        ("seventies", "54294f8d12b98d72"),
        ("cross", "2e7d53f87ec3d76f"),
        ("teal_orange", "747aae73aaebd8fd"),
        ("gritty", "f3c58ca3655e347d"),
        ("smoky", "036a3aaa13d6e345"),
        ("autumn", "6192ea2d2ed92530"),
        ("winter", "c725aa26eba30e0d"),
    ];

    fn fingerprint(f: &ArtFilter) -> String {
        let mut values: Vec<String> = f.values.iter().map(|(k, v)| format!("{k}={v}")).collect();
        values.sort();
        storylight_ingest::rendered::look_hash(0, 0, values.join(" ").as_bytes())
    }

    #[test]
    fn the_shipped_numbers_stay() {
        let now: Vec<(&str, String)> = ALL.iter().map(|f| (f.id, fingerprint(f))).collect();
        let rows: String = now.iter().map(|(id, h)| format!("        (\"{id}\", \"{h}\"),\n")).collect();
        let pinned: Vec<(&str, String)> = SHIPPED.iter().map(|(id, h)| (*id, h.to_string())).collect();
        assert_eq!(now, pinned, "a shipped recipe changed (give the new numbers a new id), or a filter was added: add its row.\n{rows}");
    }
}

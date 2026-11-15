//! The built-in vibes (#828 slice 1a): looks that ship with Storylight, in our own words and numbers.
//!
//! A built-in is not a photo's saved look. It is authored as slider numbers (Develop's units: Exposure in stops, the rest -100..100), and what
//! those numbers DO to a picture is measured once, over a fixed set of varied photos (`examples/builtin_vibes.rs`): for each photo the look of
//! the render with the numbers on, less the look of the neutral render, and the MEDIAN of those changes over the photos is the [`LookDelta`]
//! kept here, as numbers only (no photo, no picture). Applying a built-in always takes the relative path of a vibe (`look::relative_targets`:
//! the target photo's own neutral look plus the change), so each photo gets the same visible change whatever light it was shot in, and the
//! solve finds the sliders that make it. The slider numbers are what a photo in other light would be given if the solve could not run; they are
//! not what is applied.
//!
//! The deltas are re-measured with `cargo run --release --example builtin_vibes` when `look::MEASURE_VERSION` changes or a built-in's numbers do.
//!
//! Slice 2 (#828, JW 171): eight built-ins also carry Develop > Color numbers (the colour mixer and the colour grading). Those are NOT matched:
//! they are creative intent (a teal-and-orange split is the same choice on any photo, not a correction for the light), so a vibe puts them on as
//! absolute values times its Strength, on top of the tone and colour solve. The delta of such a built-in is measured from its Light and Colour
//! numbers only (`params_on` leaves the mixer and grading keys alone), or the solve would chase with Saturation and Temp what the mixer is about to do.

use crate::look::{ColourTargets, GradingTargets, LightTargets, LookTargets, MixerTargets, L_PERCENTILES};
use crate::PipelineParams;

/// What a built-in changes in a look: each field is a difference of looks, not a look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookDelta {
    pub cast_a: f32,
    pub cast_b: f32,
    pub chroma_mean: f32,
    pub chroma_p90: f32,
    pub lstar_p: [f32; 9],
    pub clip_white: f32,
}

impl LookDelta {
    pub const ZERO: LookDelta = LookDelta { cast_a: 0.0, cast_b: 0.0, chroma_mean: 0.0, chroma_p90: 0.0, lstar_p: [0.0; 9], clip_white: 0.0 };

    /// `developed - neutral`.
    pub fn between(neutral: &LookTargets, developed: &LookTargets) -> LookDelta {
        let mut lstar_p = [0.0f32; 9];
        for (k, slot) in lstar_p.iter_mut().enumerate() {
            *slot = developed.light.lstar_p[k] - neutral.light.lstar_p[k];
        }
        LookDelta {
            cast_a: developed.colour.cast_a - neutral.colour.cast_a,
            cast_b: developed.colour.cast_b - neutral.colour.cast_b,
            chroma_mean: developed.colour.chroma_mean - neutral.colour.chroma_mean,
            chroma_p90: developed.colour.chroma_p90 - neutral.colour.chroma_p90,
            lstar_p,
            clip_white: developed.light.clip_white - neutral.light.clip_white,
        }
    }

    /// The middle value of each field over `all` (the mean of the two middle ones for an even count).
    pub fn median(all: &[LookDelta]) -> LookDelta {
        let mid = |f: &dyn Fn(&LookDelta) -> f32| -> f32 {
            let mut v: Vec<f32> = all.iter().map(f).collect();
            v.sort_by(f32::total_cmp);
            match v.len() {
                0 => 0.0,
                n if n % 2 == 1 => v[n / 2],
                n => (v[n / 2 - 1] + v[n / 2]) / 2.0,
            }
        };
        let mut lstar_p = [0.0f32; 9];
        for (k, slot) in lstar_p.iter_mut().enumerate() {
            *slot = mid(&|d| d.lstar_p[k]);
        }
        LookDelta { cast_a: mid(&|d| d.cast_a), cast_b: mid(&|d| d.cast_b), chroma_mean: mid(&|d| d.chroma_mean), chroma_p90: mid(&|d| d.chroma_p90), lstar_p, clip_white: mid(&|d| d.clip_white) }
    }
}

/// A look to stand for "a photo" when a built-in is stored as a vibe's two looks: the delta is added to it, so what is stored is the
/// neutral look and the neutral look plus the change, as for a vibe saved from a photo. Nothing is read from it but the difference.
pub const BASELINE: LookTargets = LookTargets {
    colour: ColourTargets { cast_a: 0.0, cast_b: 0.0, chroma_mean: 30.0, chroma_p90: 55.0 },
    light: LightTargets { lstar_p: [8.0, 16.0, 24.0, 38.0, 52.0, 66.0, 78.0, 87.0, 94.0], clip_white: 0.01, face_lstar: None },
    mixer: MixerTargets::NONE,
    grading: GradingTargets::NONE,
};

/// One built-in vibe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Builtin {
    pub name: &'static str,
    /// What it is for, to browse by.
    pub group: &'static str,
    /// One line: what it does to a picture.
    pub about: &'static str,
    /// The authored numbers (Develop's units): the sliders a look decides (Light and Colour), which are solved, and the colour mixer's and the
    /// grading's (`hsl_*`, `grading_*`), which are put on as they are, times Strength.
    pub settings: &'static [(&'static str, f32)],
    /// What those numbers do, measured (the builtin_vibes example writes `builtin_vibes_deltas.rs`).
    pub delta: LookDelta,
}

/// What is authored: a name, a group, a line, the numbers.
struct Def {
    name: &'static str,
    group: &'static str,
    about: &'static str,
    settings: &'static [(&'static str, f32)],
}

impl Builtin {
    /// The authored Light and Colour numbers as pipeline parameters, on top of `base` (neutral for the measure). The mixer's and the grading's keys are
    /// not read here: they are not matched (see the module doc).
    pub fn params_on(&self, mut p: PipelineParams) -> PipelineParams {
        for (k, v) in self.settings {
            let slot = match *k {
                "exposure" => {
                    p.exposure_ev = *v;
                    continue;
                }
                "contrast" => &mut p.contrast,
                "highlights" => &mut p.highlights,
                "shadows" => &mut p.shadows,
                "whites" => &mut p.whites,
                "blacks" => &mut p.blacks,
                "temp" => &mut p.temp,
                "tint" => &mut p.tint,
                "vibrance" => &mut p.vibrance,
                "saturation" => &mut p.saturation,
                _ => continue,
            };
            *slot = v / 100.0;
        }
        p
    }

    /// The (neutral, developed) pair of looks the vibe machinery stores: [`BASELINE`], and [`BASELINE`] plus the delta.
    pub fn looks(&self) -> (LookTargets, LookTargets) {
        let mut d = BASELINE;
        d.colour.cast_a += self.delta.cast_a;
        d.colour.cast_b += self.delta.cast_b;
        d.colour.chroma_mean += self.delta.chroma_mean;
        d.colour.chroma_p90 += self.delta.chroma_p90;
        for k in 0..L_PERCENTILES.len() {
            d.light.lstar_p[k] += self.delta.lstar_p[k];
        }
        d.light.clip_white += self.delta.clip_white;
        (BASELINE, d)
    }
}

/// The groups the built-ins are browsed by, in the order they are listed.
pub const GROUPS: &[&str] = &["Clean", "Moody", "Soft", "Time and weather", "Split tone", "Seasons", "Colour tuning"];

/// Is this setting one of the colour mixer's or the grading's (#79)? Those are put on as authored, not solved.
pub fn is_colour_group_key(key: &str) -> bool {
    key.starts_with("hsl_") || key.starts_with("grading_")
}

/// Does a setting of the colour mixer or the grading stand for an AMOUNT (so Strength scales it), or for a place (a wheel's hue in degrees, Blending, Balance:
/// where the tint sits, not how much)?
pub fn colour_key_is_amount(key: &str) -> bool {
    !(key.starts_with("grading_") && (key.ends_with("_hue") || key == "grading_blending" || key == "grading_balance"))
}

const fn d(name: &'static str, group: &'static str, about: &'static str, settings: &'static [(&'static str, f32)]) -> Def {
    Def { name, group, about, settings }
}

/// How many built-ins there are.
pub const COUNT: usize = 23;

/// The built-in vibes (#828), as authored: our own names and numbers, by intent.
const DEFS: [Def; COUNT] = [
    d("True to life", "Clean", "A little more depth and a lift in the shadows; nothing you would call a style.", &[("contrast", 8.0), ("highlights", -12.0), ("shadows", 12.0), ("blacks", -8.0), ("vibrance", 8.0)]),
    d("Bright and open", "Clean", "Lighter all through, shadows opened, highlights held back.", &[("exposure", 0.35), ("highlights", -25.0), ("shadows", 35.0), ("whites", 15.0), ("blacks", 5.0), ("vibrance", 6.0)]),
    d("Punchy", "Clean", "More contrast, deeper blacks, livelier colour.", &[("contrast", 22.0), ("whites", 12.0), ("blacks", -18.0), ("vibrance", 25.0), ("saturation", 6.0)]),
    d("Vivid", "Clean", "Colour turned up, the quiet colours most.", &[("contrast", 15.0), ("vibrance", 40.0), ("saturation", 12.0)]),
    d("Crisp", "Clean", "Firm contrast with the bright parts pulled in and the shadows kept open: for landscapes.", &[("contrast", 28.0), ("highlights", -30.0), ("shadows", 20.0), ("whites", 10.0), ("blacks", -15.0), ("vibrance", 10.0)]),
    d("Dusk", "Moody", "Darker and cooler, the colour held back, the blacks deep.", &[("exposure", -0.3), ("contrast", 15.0), ("highlights", -30.0), ("blacks", -14.0), ("saturation", -14.0), ("temp", -6.0)]),
    d("Low key", "Moody", "Dark overall with strong contrast; light only where it falls.", &[("exposure", -0.5), ("contrast", 25.0), ("highlights", -20.0), ("shadows", -10.0), ("blacks", -25.0), ("saturation", -6.0)]),
    d("Slate", "Moody", "Cool, drained of colour, a little firmer.", &[("contrast", 12.0), ("highlights", -15.0), ("saturation", -35.0), ("vibrance", -10.0), ("temp", -8.0)]),
    d("Matte", "Soft", "Blacks lifted off the floor, a little less colour: a printed look.", &[("contrast", -12.0), ("whites", -8.0), ("blacks", 28.0), ("saturation", -12.0)]),
    d("Haze", "Soft", "Low contrast, shadows and blacks lifted, highlights eased.", &[("contrast", -22.0), ("highlights", -20.0), ("shadows", 25.0), ("blacks", 30.0), ("saturation", -6.0)]),
    d("Pastel", "Soft", "Light, soft and pale, with the colour kept gentle.", &[("exposure", 0.25), ("contrast", -25.0), ("shadows", 20.0), ("blacks", 18.0), ("saturation", -20.0), ("vibrance", 12.0)]),
    d("Aged", "Soft", "Faded blacks, tired colour, a little warm: an old print.", &[("contrast", -8.0), ("whites", -15.0), ("blacks", 35.0), ("saturation", -30.0), ("temp", 10.0), ("tint", 4.0)]),
    d("Golden light", "Time and weather", "Warm light, the highlights eased, the colour lifted.", &[("temp", 18.0), ("tint", 4.0), ("highlights", -15.0), ("shadows", 8.0), ("vibrance", 12.0)]),
    d("Cool morning", "Time and weather", "Cool and clear, a touch lighter.", &[("exposure", 0.1), ("temp", -16.0), ("tint", -3.0), ("highlights", -10.0), ("vibrance", 8.0)]),
    d("Overcast lift", "Time and weather", "For grey days: a little warmth, more contrast, the shadows opened.", &[("exposure", 0.15), ("temp", 8.0), ("contrast", 12.0), ("highlights", -10.0), ("shadows", 15.0), ("vibrance", 14.0)]),
    // slice 2 (#828, JW 171): the tone and colour numbers are solved; the hsl_* and grading_* ones are put on as they are, times Strength
    d("Amber and steel", "Split tone", "Warm amber in the highlights, cool steel blue in the shadows.", &[("contrast", 6.0), ("vibrance", 6.0), ("grading_shadows_hue", 220.0), ("grading_shadows_sat", 16.0), ("grading_highlights_hue", 40.0), ("grading_highlights_sat", 26.0), ("grading_balance", -10.0)]),
    d("Deep blue and ice", "Split tone", "Deep blue-violet in the shadows, a pale icy cyan in the highlights.", &[("contrast", 8.0), ("temp", -4.0), ("grading_shadows_hue", 250.0), ("grading_shadows_sat", 22.0), ("grading_highlights_hue", 190.0), ("grading_highlights_sat", 14.0)]),
    d("Teal and orange", "Split tone", "Teal shadows and orange highlights, the skin and the sky pulled apart.", &[("contrast", 10.0), ("vibrance", 8.0), ("grading_shadows_hue", 190.0), ("grading_shadows_sat", 30.0), ("grading_highlights_hue", 35.0), ("grading_highlights_sat", 30.0), ("hsl_sat_orange", 12.0), ("hsl_lum_blue", -10.0), ("hsl_sat_aqua", 8.0)]),
    d("Autumn", "Seasons", "Greens turned toward gold, the oranges and yellows richer, a warm shadow.", &[("temp", 6.0), ("contrast", 6.0), ("vibrance", 6.0), ("hsl_hue_green", -35.0), ("hsl_sat_green", -20.0), ("hsl_sat_orange", 18.0), ("hsl_sat_yellow", 12.0), ("hsl_lum_orange", 6.0), ("grading_shadows_hue", 25.0), ("grading_shadows_sat", 12.0)]),
    d("Winter", "Seasons", "Cool and quiet: the warm colours drained, a blue cast in the light and the shade.", &[("temp", -10.0), ("contrast", 4.0), ("exposure", 0.05), ("hsl_sat_orange", -18.0), ("hsl_sat_yellow", -25.0), ("hsl_sat_green", -30.0), ("hsl_lum_blue", 8.0), ("grading_highlights_hue", 210.0), ("grading_highlights_sat", 14.0), ("grading_shadows_hue", 235.0), ("grading_shadows_sat", 12.0)]),
    d("Summer haze", "Seasons", "Light and warm, the sky softened and the blacks lifted, a golden glow in the highlights.", &[("exposure", 0.15), ("contrast", -10.0), ("blacks", 14.0), ("temp", 8.0), ("highlights", -10.0), ("hsl_sat_blue", -12.0), ("hsl_lum_blue", 12.0), ("hsl_sat_yellow", 10.0), ("grading_highlights_hue", 50.0), ("grading_highlights_sat", 18.0), ("grading_shadows_hue", 30.0), ("grading_shadows_sat", 8.0)]),
    d("Warm skin", "Colour tuning", "Skin a little warmer and lighter, the reds calmer, the yellows evened out.", &[("temp", 4.0), ("vibrance", 4.0), ("shadows", 6.0), ("hsl_sat_orange", 10.0), ("hsl_lum_orange", 12.0), ("hsl_sat_red", -6.0), ("hsl_hue_red", 6.0), ("hsl_sat_yellow", -10.0)]),
    d("Muted greens", "Colour tuning", "Leaves and grass calmer and darker, the yellow-greens eased toward olive.", &[("vibrance", -4.0), ("hsl_sat_green", -45.0), ("hsl_lum_green", -12.0), ("hsl_hue_green", 12.0), ("hsl_sat_yellow", -20.0), ("hsl_hue_yellow", -10.0)]),
];

/// The built-ins with their measured deltas.
pub const BUILTINS: [Builtin; COUNT] = build();

const fn build() -> [Builtin; COUNT] {
    let mut out = [Builtin { name: "", group: "", about: "", settings: &[], delta: LookDelta::ZERO }; COUNT];
    let mut i = 0;
    while i < COUNT {
        out[i] = Builtin { name: DEFS[i].name, group: DEFS[i].group, about: DEFS[i].about, settings: DEFS[i].settings, delta: crate::builtin_vibes_deltas::DELTAS[i] };
        i += 1;
    }
    out
}

/// The built-in called `name`, however it is cased.
pub fn find(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.name.eq_ignore_ascii_case(name.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::relative_targets;

    /// #828 1a: about fifteen, each in a known group, with a line, a name nobody else has, and only sliders a look decides.
    #[test]
    fn the_built_ins_are_named_grouped_and_use_only_what_a_look_decides() {
        assert_eq!(BUILTINS.len(), COUNT);
        let mut names: Vec<String> = BUILTINS.iter().map(|b| b.name.to_lowercase()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), BUILTINS.len(), "no two share a name");
        for b in BUILTINS {
            assert!(GROUPS.contains(&b.group), "{} is in a known group", b.name);
            assert!(!b.about.is_empty() && b.about.len() <= 120, "{} says in a line what it does", b.name);
            assert!(!b.name.is_empty() && b.name.chars().count() <= 60);
            for (k, v) in b.settings {
                let tone = ["exposure", "contrast", "highlights", "shadows", "whites", "blacks", "temp", "tint", "vibrance", "saturation"].contains(k);
                assert!(tone || is_colour_group_key(k), "{}: {k} is a Light, Colour, colour mixer or grading slider", b.name);
                if is_colour_group_key(k) {
                    let hue = k.starts_with("grading_") && k.ends_with("_hue");
                    assert!(if hue { (0.0..=360.0).contains(v) } else { v.abs() <= 100.0 }, "{}: {k} {v} is in range", b.name);
                } else {
                    assert!(v.abs() <= if *k == "exposure" { 4.0 } else { 100.0 }, "{}: {k} {v} is in range", b.name);
                }
            }
        }
        for g in GROUPS {
            assert!(BUILTINS.iter().any(|b| b.group == *g), "the group {g} has built-ins");
        }
    }

    /// Every built-in has been measured (a zero delta is one the example has not been run for), and a built-in that brightens, darkens or
    /// drains colour says so in the way it moved: the measured change agrees with the words.
    #[test]
    fn the_built_ins_have_measured_deltas_that_agree_with_what_they_say() {
        for b in &BUILTINS {
            assert!(b.delta != LookDelta::ZERO, "{} has not been measured: run the builtin_vibes example", b.name);
        }
        let d = |n: &str| find(n).unwrap().delta;
        assert!(d("Bright and open").lstar_p[4] > 3.0, "brighter");
        assert!(d("Low key").lstar_p[4] < -5.0 && d("Dusk").lstar_p[4] < -2.0, "darker");
        assert!(d("Pastel").lstar_p[1] > 3.0 && d("Matte").lstar_p[1] > 1.0 && d("Haze").lstar_p[1] > 2.0, "blacks lifted");
        assert!(d("Slate").chroma_mean < -2.0 && d("Aged").chroma_mean < -2.0 && d("Pastel").chroma_mean < -2.0, "drained of colour");
        assert!(d("Vivid").chroma_mean > 2.0 && d("Punchy").chroma_mean > 1.0, "more colour");
        assert!(d("Golden light").cast_b > 0.5 && d("Cool morning").cast_b < -0.5, "warmer and cooler");
    }

    /// The stored pair of looks carries exactly the delta: applying it to another photo's neutral look adds the same change.
    #[test]
    fn a_built_ins_looks_carry_its_delta_to_any_photo() {
        let mut delta = LookDelta::ZERO;
        delta.cast_b = 4.0;
        delta.chroma_mean = -3.0;
        delta.lstar_p = [2.0, 3.0, 4.0, 5.0, 6.0, 6.0, 5.0, 3.0, 1.0];
        let built = Builtin { name: "t", group: "Clean", about: "t", settings: &[], delta };
        let (neutral, developed) = built.looks();
        let mut photo = BASELINE;
        photo.colour = ColourTargets { cast_a: 1.0, cast_b: -2.0, chroma_mean: 40.0, chroma_p90: 70.0 };
        photo.light.lstar_p = [5.0, 12.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0];
        let got = relative_targets(&photo, &neutral, &developed);
        assert!((got.colour.cast_b - 2.0).abs() < 1e-4 && (got.colour.chroma_mean - 37.0).abs() < 1e-4);
        for k in 0..9 {
            assert!((got.light.lstar_p[k] - (photo.light.lstar_p[k] + delta.lstar_p[k])).abs() < 1e-4, "L* percentile {k}");
        }
        assert_eq!(LookDelta::between(&neutral, &developed), delta);
    }

    #[test]
    fn the_median_of_deltas_is_the_middle_of_each_field() {
        let mk = |x: f32| LookDelta { cast_a: x, cast_b: -x, chroma_mean: 2.0 * x, chroma_p90: 0.0, lstar_p: [x; 9], clip_white: 0.0 };
        let m = LookDelta::median(&[mk(1.0), mk(9.0), mk(3.0)]);
        assert_eq!((m.cast_a, m.cast_b, m.chroma_mean, m.lstar_p[4]), (3.0, -3.0, 6.0, 3.0));
        assert_eq!(LookDelta::median(&[mk(1.0), mk(3.0)]).cast_a, 2.0);
        assert_eq!(LookDelta::median(&[]), LookDelta::ZERO);
    }

    /// The numbers move the params in Develop's units: stops for Exposure, a hundredth for the rest.
    #[test]
    fn the_authored_numbers_become_pipeline_params() {
        let p = find("bright and OPEN").unwrap().params_on(PipelineParams::default());
        assert!((p.exposure_ev - 0.35).abs() < 1e-6 && (p.shadows - 0.35).abs() < 1e-6 && (p.highlights + 0.25).abs() < 1e-6);
        assert!(find("no such").is_none());
    }
}

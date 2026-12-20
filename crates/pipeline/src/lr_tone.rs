//! Lightroom's Light and colour sliders as MEASURED, in display terms (todo #543).
//!
//! Storylight's own tone sliders were built from first principles in scene-linear light, and they are not
//! Lightroom's: against JW's one-slider-at-a-time Lightroom exports of three R5 raws they were 1.5 to 10 times too
//! strong, or acted over the wrong part of the picture (`_pictures/calib543/*_results.txt`). A raw now gets
//! Blacks, Shadows, Highlights, Whites and Contrast the way it gets its default look: after it, on what the screen
//! shows. The effect of a slider is a table: for each slider value (the UI's -100..100 as -1..1) and each tone (the
//! display level the picture has without the slider, as a share of 255), how many display levels Lightroom moved the
//! pixel, as a share of 255. The five effects are added and applied as one neutral lift or drop in display level,
//! the way a black point moves.
//!
//! Measured at the values JW exported and averaged over the photos; between knots it is linear in the value and
//! in the tone. The rows at -100 and +100 continue the last two measured rows on their side, so they are the
//! least certain. The shader carries its own copy of each table; a test pins them. Re-measure with
//! `_pictures/calib543/measure_slider.py` and rebuild this file with `gen_lr_tone.py` if Lightroom changes.

/// The tone knots, as display levels / 255: the middles of the bins the effect was measured in.
pub const TONE_KNOTS: [f32; 9] = [8.0 / 255.0, 24.0 / 255.0, 48.0 / 255.0, 80.0 / 255.0, 112.0 / 255.0, 144.0 / 255.0, 176.0 / 255.0, 208.0 / 255.0, 240.0 / 255.0];

pub const VALUE_KNOTS: [f32; 11] = [-1.0, -0.8, -0.6, -0.4, -0.2, 0.0, 0.2, 0.4, 0.6, 0.8, 1.0];

/// One slider's effect: `VALUE_KNOTS.len()` rows of `TONE_KNOTS.len()` columns.
pub struct Effect {
    pub rows: [f32; 99],
}

pub const BLACKS: Effect = Effect {
    rows: [
    -0.04549, -0.09627, -0.17980, -0.19490, -0.15784, -0.12333, -0.08196, -0.04294, -0.01765,
    -0.04451, -0.09173, -0.13552, -0.13281, -0.10618, -0.08167, -0.05366, -0.02768, -0.01065,
    -0.04353, -0.08719, -0.09124, -0.07072, -0.05451, -0.04000, -0.02536, -0.01242, -0.00366,
    -0.03412, -0.05758, -0.05647, -0.04346, -0.03346, -0.02451, -0.01549, -0.00758, -0.00222,
    -0.02471, -0.02797, -0.02170, -0.01621, -0.01242, -0.00902, -0.00562, -0.00275, -0.00078,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.01784, 0.02033, 0.01889, 0.01693, 0.01464, 0.01092, 0.00686, 0.00314, 0.00085,
    0.03569, 0.04065, 0.03778, 0.03386, 0.02928, 0.02183, 0.01373, 0.00627, 0.00170,
    0.04804, 0.05935, 0.06007, 0.05683, 0.05023, 0.03719, 0.02275, 0.01029, 0.00195,
    0.06039, 0.07804, 0.08235, 0.07980, 0.07118, 0.05255, 0.03176, 0.01431, 0.00195,
    0.07451, 0.10824, 0.11196, 0.10333, 0.08804, 0.06294, 0.03706, 0.01490, 0.00195,
    ],
};

pub const SHADOWS: Effect = Effect {
    rows: [
    -0.02784, -0.04216, -0.04490, -0.04706, -0.03843, -0.02373, -0.01137, -0.00784, -0.00667,
    -0.02490, -0.04088, -0.04490, -0.04608, -0.03765, -0.02275, -0.01020, -0.00618, -0.00422,
    -0.02196, -0.03961, -0.04490, -0.04510, -0.03686, -0.02176, -0.00902, -0.00451, -0.00176,
    -0.01529, -0.02451, -0.02294, -0.02059, -0.01569, -0.00843, -0.00353, -0.00157, -0.00023,
    -0.00922, -0.01425, -0.01516, -0.01412, -0.01085, -0.00614, -0.00275, -0.00118, -0.00023,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.00824, 0.00824, 0.00980, 0.01020, 0.00863, 0.00471, 0.00157, 0.00078, 0.00039,
    0.02059, 0.03033, 0.03425, 0.03072, 0.02301, 0.01242, 0.00549, 0.00261, 0.00076,
    0.03578, 0.04271, 0.04408, 0.03850, 0.02817, 0.01484, 0.00618, 0.00266, 0.00076,
    0.05098, 0.05510, 0.05392, 0.04627, 0.03333, 0.01725, 0.00647, 0.00266, 0.00076,
    0.06863, 0.08471, 0.07490, 0.05882, 0.03863, 0.01725, 0.00647, 0.00266, 0.00076,
    ],
};

pub const HIGHLIGHTS: Effect = Effect {
    rows: [
    -0.00013, -0.00078, -0.00248, -0.00804, -0.02157, -0.04471, -0.08216, -0.11255, -0.08686,
    -0.00013, -0.00078, -0.00248, -0.00765, -0.01529, -0.03118, -0.06059, -0.08392, -0.05784,
    -0.00013, -0.00078, -0.00248, -0.00706, -0.01059, -0.01647, -0.03059, -0.04667, -0.04118,
    0.00000, -0.00019, -0.00118, -0.00245, -0.00431, -0.00745, -0.01569, -0.02549, -0.01843,
    0.00000, -0.00019, -0.00118, -0.00245, -0.00431, -0.00745, -0.01569, -0.01980, -0.01333,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.00000, 0.00000, 0.00039, 0.00118, 0.00196, 0.00275, 0.00745, 0.01255, 0.00863,
    0.00019, 0.00049, 0.00216, 0.00432, 0.00764, 0.01353, 0.02696, 0.03706, 0.02558,
    0.00019, 0.00049, 0.00216, 0.00432, 0.00764, 0.01353, 0.02696, 0.03706, 0.02558,
    0.00078, 0.00235, 0.00588, 0.01098, 0.02137, 0.04441, 0.07530, 0.08264, 0.05039,
    0.00118, 0.01176, 0.01294, 0.01157, 0.02137, 0.04441, 0.07530, 0.08264, 0.05039,
    ],
};

pub const WHITES: Effect = Effect {
    rows: [
    -0.00039, -0.00079, -0.00277, -0.01150, -0.02686, -0.04353, -0.06392, -0.09118, -0.09588,
    -0.00039, -0.00079, -0.00277, -0.01150, -0.02480, -0.03941, -0.05641, -0.07565, -0.07304,
    -0.00039, -0.00079, -0.00277, -0.01150, -0.02275, -0.03529, -0.04889, -0.06013, -0.05020,
    -0.00039, -0.00079, -0.00277, -0.00902, -0.01693, -0.02549, -0.03399, -0.04013, -0.03248,
    -0.00039, -0.00079, -0.00277, -0.00641, -0.01111, -0.01569, -0.01908, -0.02013, -0.01477,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.00020, 0.00059, 0.00163, 0.00379, 0.00732, 0.01098, 0.01497, 0.01974, 0.01673,
    0.00039, 0.00118, 0.00327, 0.00758, 0.01464, 0.02196, 0.02993, 0.03948, 0.03346,
    0.00137, 0.00353, 0.01026, 0.02310, 0.04291, 0.05961, 0.07477, 0.07905, 0.04379,
    0.00235, 0.00588, 0.01725, 0.03863, 0.07118, 0.09725, 0.11961, 0.11863, 0.05412,
    0.00471, 0.02294, 0.04235, 0.07529, 0.12373, 0.15529, 0.17235, 0.13490, 0.05569,
    ],
};

pub const CONTRAST: Effect = Effect {
    rows: [
    0.06980, 0.08765, 0.08196, 0.04686, 0.00441, -0.05255, -0.07588, -0.07529, -0.05392,
    0.05333, 0.06794, 0.06725, 0.04333, 0.00441, -0.03961, -0.06235, -0.06294, -0.04333,
    0.03686, 0.04824, 0.05255, 0.03980, 0.00441, -0.02667, -0.04882, -0.05059, -0.03275,
    0.02402, 0.03186, 0.03520, 0.02696, 0.00441, -0.01804, -0.03275, -0.03343, -0.02137,
    0.01118, 0.01549, 0.01784, 0.01412, 0.00373, -0.00941, -0.01667, -0.01627, -0.01000,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    -0.01049, -0.01637, -0.01931, -0.01588, -0.00422, 0.01069, 0.01843, 0.01755, 0.01059,
    -0.02098, -0.03275, -0.03863, -0.03176, -0.00843, 0.02137, 0.03686, 0.03510, 0.02118,
    -0.02794, -0.04804, -0.05794, -0.04784, -0.01013, 0.03196, 0.05520, 0.05255, 0.03157,
    -0.03490, -0.06205, -0.07725, -0.06079, -0.01013, 0.04255, 0.07176, 0.07000, 0.04010,
    -0.04078, -0.06205, -0.07725, -0.06079, -0.01013, 0.05490, 0.07176, 0.07078, 0.04010,
    ],
};

pub const VIBRANCE: Effect = Effect {
    rows: [
    -0.05000, -0.13850, -0.21550, -0.29600, -0.39400, -0.50700, -0.50700, -0.50700, -0.50700,
    -0.04475, -0.11475, -0.17800, -0.24350, -0.32550, -0.41300, -0.41300, -0.41300, -0.41300,
    -0.03950, -0.09100, -0.14050, -0.19100, -0.25700, -0.31900, -0.31900, -0.31900, -0.31900,
    -0.02625, -0.06200, -0.09600, -0.13100, -0.17925, -0.22000, -0.22000, -0.22000, -0.22000,
    -0.01300, -0.03300, -0.05150, -0.07100, -0.10150, -0.12100, -0.12100, -0.12100, -0.12100,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.00750, 0.01375, 0.02175, 0.02925, 0.03875, 0.03900, 0.03900, 0.03900, 0.03900,
    0.01500, 0.02750, 0.04350, 0.05850, 0.07750, 0.07800, 0.07800, 0.07800, 0.07800,
    0.03075, 0.05675, 0.09000, 0.12325, 0.15900, 0.12825, 0.12825, 0.12825, 0.12825,
    0.04650, 0.08600, 0.13650, 0.18800, 0.24050, 0.17850, 0.17850, 0.17850, 0.17850,
    0.16100, 0.18350, 0.23200, 0.27100, 0.29350, 0.17850, 0.17850, 0.17850, 0.17850,
    ],
};

pub const SATURATION: Effect = Effect {
    rows: [
    -0.05000, -0.15000, -0.25000, -0.37500, -0.57500, -0.85000, -0.90000, -0.95000, -1.00000,
    -0.04250, -0.11650, -0.19550, -0.29375, -0.45425, -0.64350, -0.64350, -0.64350, -0.64350,
    -0.03500, -0.08300, -0.14100, -0.21250, -0.33350, -0.43700, -0.43700, -0.43700, -0.43700,
    -0.02500, -0.05700, -0.09700, -0.14900, -0.23300, -0.32600, -0.32600, -0.32600, -0.32600,
    -0.01000, -0.02800, -0.04750, -0.07150, -0.12000, -0.15800, -0.15800, -0.15800, -0.15800,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.01300, 0.02950, 0.04975, 0.08550, 0.16275, 0.09575, 0.09575, 0.09575, 0.09575,
    0.02600, 0.05900, 0.09950, 0.17100, 0.32550, 0.19150, 0.19150, 0.19150, 0.19150,
    0.04025, 0.09675, 0.15400, 0.25875, 0.37375, 0.19250, 0.19250, 0.19250, 0.19250,
    0.05450, 0.13450, 0.20850, 0.34650, 0.42200, 0.19350, 0.19350, 0.19350, 0.19350,
    0.17400, 0.20450, 0.26700, 0.37400, 0.42200, 0.19350, 0.19350, 0.19350, 0.19350,
    ],
};

/// The texture the shaders read: [`TABLE_WIDTH`] texels wide ([`TONE_KNOTS`]), each table's [`VALUE_KNOTS`] rows
/// stacked in the order Blacks, Shadows, Highlights, Whites, Contrast, Vibrance, Saturation ([`TABLE_HEIGHT`] rows;
/// the last two are read on [`SAT_KNOTS`]).
pub const TABLE_WIDTH: u32 = 9;
pub const TABLE_HEIGHT: u32 = 77;

/// The five tables as the texels of that texture, row by row.
pub fn table_texels() -> Vec<f32> {
    let mut out = Vec::with_capacity((TABLE_WIDTH * TABLE_HEIGHT) as usize);
    for e in [&BLACKS, &SHADOWS, &HIGHLIGHTS, &WHITES, &CONTRAST, &VIBRANCE, &SATURATION] {
        out.extend_from_slice(&e.rows);
    }
    out
}

/// The saturation knots Vibrance and Saturation are tabulated at (HSV saturation of the pixel without the slider:
/// the middles of the bins 0-.1, .1-.2, .2-.3, .3-.45, .45-.7, .7-1; the last three columns repeat the last bin).
pub const SAT_KNOTS: [f32; 9] = [0.05, 0.15, 0.25, 0.375, 0.575, 0.85, 0.9, 0.95, 1.0];

impl Effect {
    /// The change in display level (as a share of 255) at slider value `v` (-1..1) for a pixel whose display
    /// luma is `y` (0..1): linear between the knots in both, held at the ends.
    pub fn at(&self, v: f32, y: f32) -> f32 {
        self.at_on(&TONE_KNOTS, v, y)
    }

    /// [`Effect::at`] over any nine increasing knots on the second axis ([`SAT_KNOTS`] for the colour sliders: then
    /// the result is the change of HSV saturation).
    pub fn at_on(&self, knots: &[f32; 9], v: f32, y: f32) -> f32 {
        let n = VALUE_KNOTS.len();
        let v = v.clamp(VALUE_KNOTS[0], VALUE_KNOTS[n - 1]);
        let mut i = 0;
        while i < n - 2 && v > VALUE_KNOTS[i + 1] {
            i += 1;
        }
        let tv = ((v - VALUE_KNOTS[i]) / (VALUE_KNOTS[i + 1] - VALUE_KNOTS[i])).clamp(0.0, 1.0);
        let row = |r: usize| -> f32 {
            let y = y.clamp(knots[0], knots[8]);
            let mut j = 0;
            while j < 7 && y > knots[j + 1] {
                j += 1;
            }
            let ty = ((y - knots[j]) / (knots[j + 1] - knots[j])).clamp(0.0, 1.0);
            self.rows[r * 9 + j] * (1.0 - ty) + self.rows[r * 9 + j + 1] * ty
        };
        row(i) * (1.0 - tv) + row(i + 1) * tv
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> [(&'static str, &'static Effect); 5] {
        [("blacks", &BLACKS), ("shadows", &SHADOWS), ("highlights", &HIGHLIGHTS), ("whites", &WHITES), ("contrast", &CONTRAST)]
    }

    fn colour() -> [(&'static str, &'static Effect); 2] {
        [("vibrance", &VIBRANCE), ("saturation", &SATURATION)]
    }

    /// The numbers Lightroom's exports gave (mean over the photos, display levels), read back off the table.
    #[test]
    fn the_tables_read_back_what_was_measured() {
        let at = |e: &Effect, v: f32, level: f32| e.at(v, level / 255.0) * 255.0;
        // Blacks +80 lifts the shadows and mids about 20 levels, flat from tone 48 to 112, and leaves the top alone.
        assert!((at(&BLACKS, 0.8, 48.0) - 21.0).abs() < 0.3 && (at(&BLACKS, 0.8, 112.0) - 18.1).abs() < 0.3);
        assert!(at(&BLACKS, 0.8, 240.0).abs() < 1.5);
        // Blacks -20 is a gentle -5 to -7, -60 about -23: the negative side is not linear in the value.
        assert!((at(&BLACKS, -0.2, 24.0) + 7.1).abs() < 0.3 && (at(&BLACKS, -0.6, 48.0) + 23.3).abs() < 0.3);
        // Whites +80 does nothing in the shadows and lifts the upper mids and top 25 to 30 levels.
        assert!(at(&WHITES, 0.8, 24.0) < 3.0 && at(&WHITES, 0.8, 176.0) > 22.0 && at(&WHITES, 0.8, 176.0) < 36.0);
        // Contrast +80 lowers the shadows and raises the top, crossing zero between tone 112 and 144.
        assert!(at(&CONTRAST, 0.8, 48.0) < -12.0 && at(&CONTRAST, 0.8, 176.0) > 12.0);
        assert!(at(&CONTRAST, 0.8, 112.0) < 1.0 && at(&CONTRAST, 0.8, 144.0) > 0.0, "the pivot is near tone 130");
        // Shadows +80 lifts the shadows and low mids, peaking in the shadows, nothing at the top.
        assert!(at(&SHADOWS, 0.8, 48.0) > 8.0 && at(&SHADOWS, 0.8, 240.0).abs() < 2.0);
    }

    /// What Lightroom's Saturation and Vibrance did to HSV saturation, read back off the tables (bird + sunrise mean).
    #[test]
    fn the_colour_tables_read_back_what_was_measured() {
        // Saturation +80 adds about 0.05 to a grey-ish pixel and 0.2 to 0.4 to a mid-saturated one; Vibrance +80
        // adds less than Saturation at the higher saturations, about the same at the lowest.
        assert!((SATURATION.at_on(&SAT_KNOTS, 0.8, 0.05) - 0.054).abs() < 0.01);
        assert!((SATURATION.at_on(&SAT_KNOTS, 0.8, 0.375) - 0.35).abs() < 0.05);
        assert!(VIBRANCE.at_on(&SAT_KNOTS, 0.8, 0.375) < SATURATION.at_on(&SAT_KNOTS, 0.8, 0.375) - 0.05);
        assert!((VIBRANCE.at_on(&SAT_KNOTS, 0.8, 0.05) - SATURATION.at_on(&SAT_KNOTS, 0.8, 0.05)).abs() < 0.03);
        // -60 takes about half of a saturated pixel's colour for Saturation, a little less for Vibrance.
        assert!(SATURATION.at_on(&SAT_KNOTS, -0.6, 0.575) < -0.25);
        assert!(VIBRANCE.at_on(&SAT_KNOTS, -0.6, 0.575) > SATURATION.at_on(&SAT_KNOTS, -0.6, 0.575));
        // Saturation -100 is monochrome: every pixel loses what it has.
        for s in SAT_KNOTS {
            assert!((SATURATION.at_on(&SAT_KNOTS, -1.0, s) + s).abs() < 1e-4, "{s}");
        }
    }

    /// Zero does nothing, and more of a colour slider is never less saturation, whatever the pixel.
    #[test]
    fn the_colour_sliders_are_nothing_at_zero_and_monotone_in_the_value() {
        for (name, e) in colour() {
            for k in 0..=20 {
                let s = k as f32 / 20.0;
                assert_eq!(e.at_on(&SAT_KNOTS, 0.0, s), 0.0, "{name}");
                let mut last = f32::MIN;
                for v in -100..=100 {
                    let x = e.at_on(&SAT_KNOTS, v as f32 / 100.0, s);
                    assert!(x >= last - 0.002, "{name} s {s} value {v}: {x} after {last}");
                    last = x;
                }
            }
        }
    }

    /// #1079: a bigger slider value never does less. Along each side of every tone column of the Light sliders the effect keeps its direction and grows (or stays),
    /// within 0.0005 (a tenth of a display level). The measured tables had steps back (Highlights +60 weaker than +40, and +100 than +80), so a slider
    /// seemed to stop working before its end.
    #[test]
    fn the_light_sliders_never_do_less_at_a_bigger_value() {
        for (name, e) in all() {
            for col in 0..9 {
                for side in [[5usize, 6, 7, 8, 9, 10], [5, 4, 3, 2, 1, 0]] {
                    let v: Vec<f32> = side.iter().map(|&r| e.rows[r * 9 + col]).collect();
                    let sgn = if v[1..5].iter().sum::<f32>() >= 0.0 { 1.0 } else { -1.0 };
                    for k in 1..v.len() {
                        assert!(
                            sgn * v[k] >= sgn * v[k - 1] - 0.0005 && sgn * v[k] >= -0.0005,
                            "{name} tone column {col}, value step {k}: {} after {}",
                            v[k],
                            v[k - 1]
                        );
                    }
                }
            }
        }
    }

    /// Zero does nothing at any tone, for every slider.
    #[test]
    fn zero_does_nothing() {
        for (name, e) in all() {
            for k in 0..=100 {
                assert_eq!(e.at(0.0, k as f32 / 100.0), 0.0, "{name}");
            }
        }
    }

    /// More of Blacks, Shadows, Highlights or Whites is never less lift, at any tone (Contrast is the other way at
    /// the dark end by nature, and has its own test).
    #[test]
    fn the_light_sliders_are_monotone_in_the_value() {
        for (name, e) in all().into_iter().filter(|(n, _)| *n != "contrast") {
            for k in 0..=100 {
                let y = k as f32 / 100.0;
                let mut last = f32::MIN;
                for s in -100..=100 {
                    let x = e.at(s as f32 / 100.0, y);
                    assert!(x >= last - 0.5 / 255.0, "{name} y {y} value {s}: {x} after {last}");
                    last = x;
                }
            }
        }
    }

    /// Contrast moves the two ends of the range apart: at every value above zero the dark end goes down and the
    /// light end up, and the other way below zero.
    #[test]
    fn contrast_pushes_the_ends_apart() {
        for s in 1..=100 {
            let v = s as f32 / 100.0;
            assert!(CONTRAST.at(v, 0.1) <= 0.0 && CONTRAST.at(v, 0.85) >= 0.0, "+{s}");
            assert!(CONTRAST.at(-v, 0.1) >= 0.0 && CONTRAST.at(-v, 0.85) <= 0.0, "-{s}");
        }
    }

    /// Blacks and Shadows leave a pure white nearly alone; Whites and Highlights leave the deep shadows alone. At the
    /// +-100 ends (measured from Lightroom's exports, batch H) Blacks does move the brightest tones, by about 4 levels
    /// at -100 (Lightroom's Blacks reaches up into the highlights a little), so the limit there is 6.
    #[test]
    fn each_slider_stays_in_its_part_of_the_range() {
        for v in [-1.0f32, -0.6, 0.4, 1.0] {
            let blacks_limit = if v.abs() > 0.99 { 6.0 } else { 3.0 };
            assert!(BLACKS.at(v, 1.0).abs() * 255.0 < blacks_limit && BLACKS.at(v, 0.95).abs() * 255.0 < blacks_limit, "blacks {v}");
            assert!(SHADOWS.at(v, 1.0).abs() * 255.0 < 3.0, "shadows {v}");
            assert!(WHITES.at(v, 0.03).abs() * 255.0 < 3.0, "whites {v}");
            assert!(HIGHLIGHTS.at(v, 0.03).abs() * 255.0 < 3.0, "highlights {v}");
        }
    }

    /// The shader reads the tables from a texture and reads its place in them from a few constants: the five tables
    /// stacked in this order, the value knots 0.2 apart (it works the row out by arithmetic), the tone knots its own copy.
    #[test]
    fn the_shader_reads_the_tables_where_they_are() {
        let src = include_str!("shaders/pipeline_common.wgsl");
        assert_eq!(table_texels().len(), (TABLE_WIDTH * TABLE_HEIGHT) as usize);
        for (name, e) in all().into_iter().chain(colour()) {
            let k = VALUE_KNOTS.len();
            let at = match name {
                "blacks" => 0,
                "shadows" => 1,
                "highlights" => 2,
                "whites" => 3,
                "contrast" => 4,
                "vibrance" => 5,
                _ => 6,
            };
            assert_eq!(&table_texels()[at * k * 9..(at + 1) * k * 9], &e.rows[..], "{name}");
            let konst = format!("const LR_ROW_{} = {};", name.to_uppercase(), at * k);
            assert!(src.contains(&konst), "{konst}");
        }
        for (i, v) in VALUE_KNOTS.iter().enumerate() {
            assert!((v - (-1.0 + 0.2 * i as f32)).abs() < 1e-6, "value knot {i} is {v}: the shader steps by 0.2");
        }
        assert!(src.contains("(clamp(v_in, -1.0, 1.0) + 1.0) * 5.0"));
        let head = "var<private> LR_SAT_Y: array<f32, 9> = array<f32, 9>(";
        let start = src.find(head).expect("LR_SAT_Y in the shader") + head.len();
        let body = &src[start..start + src[start..].find(");").unwrap()];
        let nums: Vec<f32> = body.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect();
        assert_eq!(nums, SAT_KNOTS.to_vec());
        let head = "var<private> LR_TONE_Y: array<f32, 9> = array<f32, 9>(";
        let start = src.find(head).expect("LR_TONE_Y in the shader") + head.len();
        let body = &src[start..start + src[start..].find(");").unwrap()];
        let nums: Vec<f32> = body.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect();
        assert_eq!(nums.len(), 9);
        for (a, b) in nums.iter().zip(TONE_KNOTS.iter()) {
            assert!((a - b).abs() < 1e-5, "{a} vs {b}");
        }
    }
}

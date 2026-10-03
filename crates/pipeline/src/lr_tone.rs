//! Lightroom's Light sliders as MEASURED, in display terms (todo #543).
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
    -0.06235, -0.14641, -0.16078, -0.12523, -0.09660, -0.07098, -0.04510, -0.02209, -0.00654,
    -0.05294, -0.11680, -0.12601, -0.09797, -0.07556, -0.05549, -0.03523, -0.01725, -0.00510,
    -0.04353, -0.08719, -0.09124, -0.07072, -0.05451, -0.04000, -0.02536, -0.01242, -0.00366,
    -0.03412, -0.05758, -0.05647, -0.04346, -0.03346, -0.02451, -0.01549, -0.00758, -0.00222,
    -0.02471, -0.02797, -0.02170, -0.01621, -0.01242, -0.00902, -0.00562, -0.00275, -0.00078,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.01784, 0.02033, 0.01889, 0.01693, 0.01464, 0.01092, 0.00686, 0.00314, 0.00085,
    0.03569, 0.04065, 0.03778, 0.03386, 0.02928, 0.02183, 0.01373, 0.00627, 0.00170,
    0.04804, 0.05935, 0.06007, 0.05683, 0.05023, 0.03719, 0.02275, 0.01029, 0.00252,
    0.06039, 0.07804, 0.08235, 0.07980, 0.07118, 0.05255, 0.03176, 0.01431, 0.00333,
    0.07275, 0.09673, 0.10464, 0.10278, 0.09212, 0.06791, 0.04078, 0.01833, 0.00415,
    ],
};

pub const SHADOWS: Effect = Effect {
    rows: [
    -0.03529, -0.06980, -0.09000, -0.09412, -0.07922, -0.04843, -0.02000, -0.01039, -0.00490,
    -0.02863, -0.05471, -0.06765, -0.06961, -0.05804, -0.03510, -0.01451, -0.00745, -0.00333,
    -0.02196, -0.03961, -0.04529, -0.04510, -0.03686, -0.02176, -0.00902, -0.00451, -0.00176,
    -0.01529, -0.02451, -0.02294, -0.02059, -0.01569, -0.00843, -0.00353, -0.00157, -0.00020,
    -0.00922, -0.01425, -0.01516, -0.01412, -0.01085, -0.00614, -0.00275, -0.00118, -0.00026,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.00824, 0.00824, 0.00980, 0.01020, 0.00863, 0.00471, 0.00157, 0.00078, 0.00039,
    0.02059, 0.03033, 0.03425, 0.03072, 0.02301, 0.01242, 0.00549, 0.00261, 0.00105,
    0.03578, 0.04271, 0.04408, 0.03850, 0.02817, 0.01484, 0.00618, 0.00307, 0.00101,
    0.05098, 0.05510, 0.05392, 0.04627, 0.03333, 0.01725, 0.00686, 0.00353, 0.00098,
    0.06618, 0.06748, 0.06376, 0.05405, 0.03850, 0.01967, 0.00755, 0.00399, 0.00095,
    ],
};

pub const HIGHLIGHTS: Effect = Effect {
    rows: [
    0.00039, -0.00000, -0.00314, -0.00824, -0.02000, -0.04588, -0.09059, -0.12118, -0.07451,
    0.00000, -0.00078, -0.00353, -0.00765, -0.01529, -0.03118, -0.06059, -0.08392, -0.05784,
    -0.00039, -0.00157, -0.00392, -0.00706, -0.01059, -0.01647, -0.03059, -0.04667, -0.04118,
    0.00000, 0.00000, -0.00118, -0.00235, -0.00392, -0.00588, -0.01529, -0.02549, -0.01843,
    0.00000, -0.00039, -0.00118, -0.00255, -0.00471, -0.00902, -0.01608, -0.01980, -0.01333,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.00000, 0.00000, 0.00039, 0.00118, 0.00196, 0.00275, 0.00745, 0.01255, 0.00863,
    0.00039, 0.00098, 0.00275, 0.00510, 0.00941, 0.01843, 0.03157, 0.03804, 0.02882,
    0.00000, 0.00000, 0.00157, 0.00353, 0.00588, 0.00863, 0.02235, 0.03608, 0.02235,
    0.00078, 0.00235, 0.00588, 0.01098, 0.02392, 0.05098, 0.08235, 0.08745, 0.05686,
    0.00157, 0.00471, 0.01020, 0.01843, 0.04196, 0.09333, 0.14235, 0.13882, 0.09137,
    ],
};

pub const WHITES: Effect = Effect {
    rows: [
    -0.00039, -0.00248, -0.00719, -0.01686, -0.03438, -0.05490, -0.07869, -0.10013, -0.08562,
    -0.00039, -0.00209, -0.00614, -0.01425, -0.02856, -0.04510, -0.06379, -0.08013, -0.06791,
    -0.00039, -0.00170, -0.00510, -0.01163, -0.02275, -0.03529, -0.04889, -0.06013, -0.05020,
    -0.00039, -0.00131, -0.00405, -0.00902, -0.01693, -0.02549, -0.03399, -0.04013, -0.03248,
    -0.00039, -0.00092, -0.00301, -0.00641, -0.01111, -0.01569, -0.01908, -0.02013, -0.01477,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.00020, 0.00059, 0.00163, 0.00379, 0.00732, 0.01098, 0.01497, 0.01974, 0.01673,
    0.00039, 0.00118, 0.00327, 0.00758, 0.01464, 0.02196, 0.02993, 0.03948, 0.03346,
    0.00137, 0.00353, 0.01026, 0.02310, 0.04291, 0.05961, 0.07477, 0.07905, 0.04379,
    0.00235, 0.00588, 0.01725, 0.03863, 0.07118, 0.09725, 0.11961, 0.11863, 0.05412,
    0.00333, 0.00824, 0.02425, 0.05415, 0.09944, 0.13490, 0.16444, 0.15820, 0.06444,
    ],
};

pub const CONTRAST: Effect = Effect {
    rows: [
    0.06255, 0.08098, 0.08725, 0.06549, 0.01549, -0.04392, -0.08098, -0.08490, -0.05549,
    0.04971, 0.06461, 0.06990, 0.05265, 0.01255, -0.03529, -0.06490, -0.06775, -0.04412,
    0.03686, 0.04824, 0.05255, 0.03980, 0.00961, -0.02667, -0.04882, -0.05059, -0.03275,
    0.02402, 0.03186, 0.03520, 0.02696, 0.00667, -0.01804, -0.03275, -0.03343, -0.02137,
    0.01118, 0.01549, 0.01784, 0.01412, 0.00373, -0.00941, -0.01667, -0.01627, -0.01000,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    -0.01049, -0.01637, -0.01931, -0.01588, -0.00422, 0.01069, 0.01843, 0.01755, 0.01059,
    -0.02098, -0.03275, -0.03863, -0.03176, -0.00843, 0.02137, 0.03686, 0.03510, 0.02118,
    -0.02794, -0.04804, -0.05794, -0.04784, -0.01294, 0.03196, 0.05520, 0.05255, 0.03157,
    -0.03490, -0.06333, -0.07725, -0.06392, -0.01745, 0.04255, 0.07353, 0.07000, 0.04196,
    -0.04186, -0.07863, -0.09657, -0.08000, -0.02196, 0.05314, 0.09186, 0.08745, 0.05235,
    ],
};

/// The texture the shaders read: [`TABLE_WIDTH`] texels wide ([`TONE_KNOTS`]), each table's [`VALUE_KNOTS`] rows
/// stacked in the order Blacks, Shadows, Highlights, Whites, Contrast ([`TABLE_HEIGHT`] rows).
pub const TABLE_WIDTH: u32 = 9;
pub const TABLE_HEIGHT: u32 = 55;

/// The five tables as the texels of that texture, row by row.
pub fn table_texels() -> Vec<f32> {
    let mut out = Vec::with_capacity((TABLE_WIDTH * TABLE_HEIGHT) as usize);
    for e in [&BLACKS, &SHADOWS, &HIGHLIGHTS, &WHITES, &CONTRAST] {
        out.extend_from_slice(&e.rows);
    }
    out
}

impl Effect {
    /// The change in display level (as a share of 255) at slider value `v` (-1..1) for a pixel whose display
    /// luma is `y` (0..1): linear between the knots in both, held at the ends.
    pub fn at(&self, v: f32, y: f32) -> f32 {
        let n = VALUE_KNOTS.len();
        let v = v.clamp(VALUE_KNOTS[0], VALUE_KNOTS[n - 1]);
        let mut i = 0;
        while i < n - 2 && v > VALUE_KNOTS[i + 1] {
            i += 1;
        }
        let tv = ((v - VALUE_KNOTS[i]) / (VALUE_KNOTS[i + 1] - VALUE_KNOTS[i])).clamp(0.0, 1.0);
        let row = |r: usize| -> f32 {
            let y = y.clamp(TONE_KNOTS[0], TONE_KNOTS[8]);
            let mut j = 0;
            while j < 7 && y > TONE_KNOTS[j + 1] {
                j += 1;
            }
            let ty = ((y - TONE_KNOTS[j]) / (TONE_KNOTS[j + 1] - TONE_KNOTS[j])).clamp(0.0, 1.0);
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

    /// Blacks and Shadows leave a pure white alone; Whites and Highlights leave the deep shadows alone.
    #[test]
    fn each_slider_stays_in_its_part_of_the_range() {
        for v in [-1.0f32, -0.6, 0.4, 1.0] {
            assert!(BLACKS.at(v, 1.0).abs() * 255.0 < 3.0 && BLACKS.at(v, 0.95).abs() * 255.0 < 3.0, "blacks {v}");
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
        for (name, e) in all() {
            let k = VALUE_KNOTS.len();
            let at = match name {
                "blacks" => 0,
                "shadows" => 1,
                "highlights" => 2,
                "whites" => 3,
                _ => 4,
            };
            assert_eq!(&table_texels()[at * k * 9..(at + 1) * k * 9], &e.rows[..], "{name}");
            let konst = format!("const LR_ROW_{} = {};", name.to_uppercase(), at * k);
            assert!(src.contains(&konst), "{konst}");
        }
        for (i, v) in VALUE_KNOTS.iter().enumerate() {
            assert!((v - (-1.0 + 0.2 * i as f32)).abs() < 1e-6, "value knot {i} is {v}: the shader steps by 0.2");
        }
        assert!(src.contains("(clamp(v_in, -1.0, 1.0) + 1.0) * 5.0"));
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

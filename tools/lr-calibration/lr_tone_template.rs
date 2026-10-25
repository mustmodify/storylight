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

%TABLES%/// The texture the shaders read: [`TABLE_WIDTH`] texels wide ([`TONE_KNOTS`]), each table's [`VALUE_KNOTS`] rows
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

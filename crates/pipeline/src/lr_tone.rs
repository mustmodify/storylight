//! Lightroom's Light sliders as MEASURED, in display terms (todo #543).
//!
//! Storylight's own tone sliders were built from first principles in scene-linear light, and they are not
//! Lightroom's: against JW's one-slider-at-a-time Lightroom exports of three R5 raws, Blacks was 3 to 10 times
//! too strong and reached far too high (`_pictures/calib543/blacks_results.txt`). A raw now gets these sliders the
//! way it gets its default look: after it, on what the screen shows. The effect of a slider is a table: for each
//! slider value (the UI's -100..100 as -1..1) and each tone (the display level the picture has without the slider,
//! as a share of 255), how many display levels Lightroom moved the pixel, as a share of 255. It is applied as
//! a neutral lift or drop of that much in display level, the way a black point moves.
//!
//! Measured at the values JW exported (Blacks: -60, -20, +40, +80; the table's -100 and +100 rows continue the
//! last two measured rows, so they are the least certain) and averaged over the photos; between knots it
//! is linear in the value and in the tone. The shader carries its own copy of each table; a test pins them.
//! Re-measure with `_pictures/calib543/measure_slider.py` and `gen_table.py` if Lightroom changes.

/// The tone knots, as display levels / 255: the middles of the bins the effect was measured in.
pub const TONE_KNOTS: [f32; 9] = [8.0 / 255.0, 24.0 / 255.0, 48.0 / 255.0, 80.0 / 255.0, 112.0 / 255.0, 144.0 / 255.0, 176.0 / 255.0, 208.0 / 255.0, 240.0 / 255.0];

/// One slider's effect: `VALUES` rows of `TONE_KNOTS.len()` columns.
pub struct Effect {
    pub values: [f32; 7],
    pub rows: [f32; 63],
}

pub const BLACKS: Effect = Effect {
    values: [-1.00, -0.60, -0.20, 0.00, 0.40, 0.80, 1.00],
    rows: [
    -0.06235, -0.14641, -0.16078, -0.12523, -0.09660, -0.07098, -0.04510, -0.02209, -0.00654,
    -0.04353, -0.08719, -0.09124, -0.07072, -0.05451, -0.04000, -0.02536, -0.01242, -0.00366,
    -0.02471, -0.02797, -0.02170, -0.01621, -0.01242, -0.00902, -0.00562, -0.00275, -0.00078,
    0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000, 0.00000,
    0.03569, 0.04065, 0.03778, 0.03386, 0.02928, 0.02183, 0.01373, 0.00627, 0.00170,
    0.06039, 0.07804, 0.08235, 0.07980, 0.07118, 0.05255, 0.03176, 0.01431, 0.00333,
    0.07275, 0.09673, 0.10464, 0.10278, 0.09212, 0.06791, 0.04078, 0.01833, 0.00415,
    ],
};

impl Effect {
    /// The change in display level (as a share of 255) at slider value `v` (-1..1) for a pixel whose display
    /// luma is `y` (0..1): linear between the knots in both, held at the ends.
    pub fn at(&self, v: f32, y: f32) -> f32 {
        let v = v.clamp(self.values[0], self.values[6]);
        let mut i = 0;
        while i < 5 && v > self.values[i + 1] {
            i += 1;
        }
        let tv = ((v - self.values[i]) / (self.values[i + 1] - self.values[i]).max(1e-6)).clamp(0.0, 1.0);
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

    /// The numbers Lightroom's exports gave (mean over the photos, display levels), read back off the table.
    #[test]
    fn blacks_reads_back_what_was_measured() {
        let at = |v: f32, level: f32| BLACKS.at(v, level / 255.0) * 255.0;
        // +80 lifts the shadows and mids about 20 levels, flat from tone 48 to 112, and leaves the top alone.
        assert!((at(0.8, 48.0) - 21.0).abs() < 0.2 && (at(0.8, 112.0) - 18.1).abs() < 0.2, "{} {}", at(0.8, 48.0), at(0.8, 112.0));
        assert!(at(0.8, 240.0).abs() < 1.5);
        // -20 is a gentle -5 to -7, -60 about -23: the negative side is not linear in the value.
        assert!((at(-0.2, 24.0) + 7.1).abs() < 0.2 && (at(-0.6, 48.0) + 23.3).abs() < 0.2);
        // Between the knots it is between them.
        let mid = at(0.6, 48.0);
        assert!(mid > at(0.4, 48.0) && mid < at(0.8, 48.0));
    }

    /// Zero does nothing at any tone, a lift never lowers and a drop never raises, and more of the slider
    /// is never less of the effect.
    #[test]
    fn blacks_is_nothing_at_zero_and_monotone_in_the_value() {
        for k in 0..=100 {
            let y = k as f32 / 100.0;
            assert_eq!(BLACKS.at(0.0, y), 0.0);
            let mut last = f32::MIN;
            for s in -100..=100 {
                let e = BLACKS.at(s as f32 / 100.0, y);
                assert!(e >= last - 1e-6, "y {y} value {s}: {e} after {last}");
                last = e;
            }
        }
    }

    /// The effect fades toward the top of the range: a pure white is not moved by Blacks.
    #[test]
    fn blacks_leaves_the_top_of_the_range_alone() {
        for v in [-1.0f32, -0.6, 0.4, 1.0] {
            assert!(BLACKS.at(v, 1.0).abs() * 255.0 < 3.0, "{v}");
            assert!(BLACKS.at(v, 0.95).abs() * 255.0 < 3.0, "{v}");
        }
    }

    /// The shader's copy of the table is this one.
    #[test]
    fn the_shader_table_matches() {
        let src = include_str!("shaders/pipeline_common.wgsl");
        let head = "var<private> LR_BLACKS_ROWS: array<f32, 63> = array<f32, 63>(";
        let start = src.find(head).expect("LR_BLACKS_ROWS in the shader") + head.len();
        let body = &src[start..start + src[start..].find(");").unwrap()];
        let nums: Vec<f32> = body.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect();
        assert_eq!(nums.len(), 63);
        for (a, b) in nums.iter().zip(BLACKS.rows.iter()) {
            assert!((a - b).abs() < 1e-6, "{a} vs {b}");
        }
        let head = "var<private> LR_TONE_Y: array<f32, 9> = array<f32, 9>(";
        let start = src.find(head).expect("LR_TONE_Y in the shader") + head.len();
        let body = &src[start..start + src[start..].find(");").unwrap()];
        let nums: Vec<f32> = body.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect();
        assert_eq!(nums.len(), 9);
        for (a, b) in nums.iter().zip(TONE_KNOTS.iter()) {
            assert!((a - b).abs() < 1e-5, "{a} vs {b}");
        }
        let head = "var<private> LR_BLACKS_VALUES: array<f32, 7> = array<f32, 7>(";
        let start = src.find(head).expect("LR_BLACKS_VALUES in the shader") + head.len();
        let body = &src[start..start + src[start..].find(");").unwrap()];
        let nums: Vec<f32> = body.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect();
        assert_eq!(nums, BLACKS.values.to_vec());
    }
}

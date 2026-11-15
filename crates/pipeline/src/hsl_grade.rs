//! HSL (the colour mixer) and colour grading (#79): Lightroom's eight-band Hue / Saturation / Luminance and its three wheels plus a Global
//! one with Blending and Balance, in OKLab. The CPU twin of `hsl_grade` in `shaders/pipeline_common.wgsl` (a test pins the constants, the GPU test
//! pins the maths); it also packs the shader's uniform rows ([`HslGrade::rows`]).
//!
//! Both act on display-linear sRGB colour, after Vibrance and Saturation (`lr_colour` for a raw, `color_boost` for any other file), HSL first and then
//! the grading. The shape is Lightroom's; the numbers marked CALIBRATE are first estimates, to be fitted against Lightroom's own exports (#895):
//!  - the eight band centres, the overlap (raised cosine, summing to one) and the largest hue shift;
//!  - what Saturation and Luminance +-100 do (chroma times 1 + s; light times 2^(1.2 l) on the colour of the band);
//!  - the grading ranges (on OKLab lightness, with Blending the width of the crossfades and Balance moving them) and the tint and lift at 100.
//! A colour with no chroma has no hue, so HSL does nothing to a grey, and Luminance is faded in with the colour's chroma.

/// The eight bands, in Lightroom's order.
pub const BANDS: [&str; 8] = ["red", "orange", "yellow", "green", "aqua", "blue", "purple", "magenta"];

/// The bands' centres as OKLab hue angles in degrees: the pure sRGB colours at HSV hues 0, 30, 60, 120, 180, 240, 270, 300. CALIBRATE.
pub const BAND_HUE_DEG: [f32; 8] = [29.23, 52.78, 109.77, 142.5, 194.77, 264.05, 293.77, 328.36];
/// The hue a band's Hue slider moves its colour by at +-100, in degrees of OKLab hue. CALIBRATE.
pub const HUE_SHIFT_DEG: f32 = 25.0;
/// Stops of light a band's Luminance slider adds at +100 (and takes at -100). CALIBRATE.
pub const LUM_STOPS: f32 = 1.2;
/// The chroma a wheel at Saturation 100 adds (OKLab a/b units), and the lightness its Luminance slider moves a range by at +-100. CALIBRATE.
pub const TINT_CHROMA: f32 = 0.10;
pub const LUM_LIFT: f32 = 0.12;
/// Where the shadow/midtone and midtone/highlight boundaries sit on OKLab lightness at Balance 0, how far Balance moves them (at +-100),
/// and the crossfade half-width at Blending 0 and 100. CALIBRATE.
pub const EDGE_SHADOW: f32 = 0.40;
pub const EDGE_HIGHLIGHT: f32 = 0.70;
pub const BALANCE_SHIFT: f32 = 0.15;
pub const FADE_MIN: f32 = 0.04;
pub const FADE_MAX: f32 = 0.30;
/// Chroma below which a colour has no hue to speak of: the gate for Luminance fades in over this range.
pub const GATE_LO: f32 = 0.005;
pub const GATE_HI: f32 = 0.04;

/// Everything the two panels hold, in the pipeline's units: band values -1..1 (Lightroom's -100..100 over 100), wheel hue in degrees of the
/// wheel's own (HSV) hue 0..360, wheel saturation 0..1, wheel luminance -1..1, Blending 0..1 (default 0.5), Balance -1..1. The wheels are
/// shadows, midtones, highlights, global.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HslGrade {
    pub hue: [f32; 8],
    pub sat: [f32; 8],
    pub lum: [f32; 8],
    pub wheel_hue: [f32; 4],
    pub wheel_sat: [f32; 4],
    pub wheel_lum: [f32; 4],
    pub blending: f32,
    pub balance: f32,
}

impl Default for HslGrade {
    fn default() -> Self {
        Self { hue: [0.0; 8], sat: [0.0; 8], lum: [0.0; 8], wheel_hue: [0.0; 4], wheel_sat: [0.0; 4], wheel_lum: [0.0; 4], blending: 0.5, balance: 0.0 }
    }
}

/// Floats [`HslGrade::rows`] writes: eleven vec4s.
pub const ROW_FLOATS: usize = 44;

// ---- OKLab (Ottosson), on linear sRGB ------------------------------------------------------------------------------------------------------

pub fn to_oklab(c: [f32; 3]) -> [f32; 3] {
    let l = (0.412_221_47 * c[0] + 0.536_332_54 * c[1] + 0.051_445_99 * c[2]).max(0.0).cbrt();
    let m = (0.211_903_5 * c[0] + 0.680_699_55 * c[1] + 0.107_396_96 * c[2]).max(0.0).cbrt();
    let s = (0.088_302_46 * c[0] + 0.281_718_84 * c[1] + 0.629_978_7 * c[2]).max(0.0).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

pub fn from_oklab(lab: [f32; 3]) -> [f32; 3] {
    let l = lab[0] + 0.396_337_78 * lab[1] + 0.215_803_76 * lab[2];
    let m = lab[0] - 0.105_561_346 * lab[1] - 0.063_854_17 * lab[2];
    let s = lab[0] - 0.089_484_18 * lab[1] - 1.291_485_5 * lab[2];
    let (l, m, s) = (l * l * l, m * m * m, s * s * s);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_93 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
        -0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The direction (a, b) of a wheel's colour in OKLab: the wheel's hue is an HSV hue (what Lightroom's wheel shows), turned into that sRGB
/// colour at full saturation and value. A wheel at Saturation 0 has no direction worth using.
pub fn wheel_direction(hue_deg: f32) -> [f32; 2] {
    let h6 = hue_deg.rem_euclid(360.0) / 60.0;
    let (i, f) = (h6.floor() as i32 % 6, h6 - h6.floor());
    let (r, g, b) = match i {
        0 => (1.0, f, 0.0),
        1 => (1.0 - f, 1.0, 0.0),
        2 => (0.0, 1.0, f),
        3 => (0.0, 1.0 - f, 1.0),
        4 => (f, 0.0, 1.0),
        _ => (1.0, 0.0, 1.0 - f),
    };
    let dec = |x: f32| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
    let lab = to_oklab([dec(r), dec(g), dec(b)]);
    let n = lab[1].hypot(lab[2]).max(1e-6);
    [lab[1] / n, lab[2] / n]
}

/// The eight bands' weights at an OKLab hue angle (degrees): raised-cosine crossfades between neighbouring centres, summing to one.
pub fn band_weights(hue_deg: f32) -> [f32; 8] {
    let mut w = [0.0f32; 8];
    for i in 0..8 {
        let c0 = BAND_HUE_DEG[i];
        let mut c1 = BAND_HUE_DEG[(i + 1) % 8];
        if c1 <= c0 {
            c1 += 360.0;
        }
        let mut h = hue_deg.rem_euclid(360.0);
        if h < c0 {
            h += 360.0;
        }
        if h >= c0 && h < c1 {
            let t = (h - c0) / (c1 - c0);
            let a = 0.5 * (1.0 + (std::f32::consts::PI * t).cos());
            w[i] += a;
            w[(i + 1) % 8] += 1.0 - a;
        }
    }
    w
}

impl HslGrade {
    /// Any slider off its default? When none is, the pass is skipped and the picture is exactly what it was.
    pub fn active(&self) -> bool {
        self.hue.iter().chain(&self.sat).chain(&self.lum).any(|v| *v != 0.0) || (0..4).any(|z| self.wheel_sat[z] != 0.0 || self.wheel_lum[z] != 0.0)
    }

    /// The zone weights (shadows, midtones, highlights) at an OKLab lightness, for this Blending and Balance; they sum to one.
    pub fn zone_weights(&self, l: f32) -> [f32; 3] {
        let fade = FADE_MIN + (FADE_MAX - FADE_MIN) * self.blending.clamp(0.0, 1.0);
        let shift = BALANCE_SHIFT * self.balance.clamp(-1.0, 1.0);
        let (e1, e2) = (EDGE_SHADOW - shift, EDGE_HIGHLIGHT - shift);
        let ws = 1.0 - smoothstep(e1 - fade, e1 + fade, l);
        let wh = smoothstep(e2 - fade, e2 + fade, l);
        let wm = (1.0 - ws - wh).max(0.0);
        let t = (ws + wm + wh).max(1e-6);
        [ws / t, wm / t, wh / t]
    }

    /// One colour (display-linear sRGB) through HSL and then the grading.
    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        if !self.active() {
            return c;
        }
        let [mut l, mut a, mut b] = to_oklab(c);
        // HSL: the bands by the colour's hue.
        let chroma = a.hypot(b);
        let w = band_weights(b.atan2(a).to_degrees());
        let (mut dh, mut ds, mut dl) = (0.0, 0.0, 0.0);
        for i in 0..8 {
            dh += w[i] * self.hue[i];
            ds += w[i] * self.sat[i];
            dl += w[i] * self.lum[i];
        }
        let gate = smoothstep(GATE_LO, GATE_HI, chroma);
        let hue = b.atan2(a) + (dh * HUE_SHIFT_DEG).to_radians();
        let chroma = chroma * (1.0 + ds).max(0.0);
        a = chroma * hue.cos();
        b = chroma * hue.sin();
        // Luminance: the colour's light times 2^(stops), as one factor on all three OKLab terms (they are linear in the cube root of the light).
        let k = (LUM_STOPS * dl * gate / 3.0).exp2();
        l *= k;
        a *= k;
        b *= k;
        // Grading: the zones by the lightness now.
        let zw = self.zone_weights(l);
        let weights = [zw[0], zw[1], zw[2], 1.0];
        for z in 0..4 {
            let d = wheel_direction(self.wheel_hue[z]);
            a += weights[z] * self.wheel_sat[z] * TINT_CHROMA * d[0];
            b += weights[z] * self.wheel_sat[z] * TINT_CHROMA * d[1];
            l += weights[z] * self.wheel_lum[z] * LUM_LIFT;
        }
        let out = from_oklab([l, a, b]);
        [out[0].max(0.0), out[1].max(0.0), out[2].max(0.0)]
    }

    /// The shader's uniform rows: hue a, hue b, sat a, sat b, lum a, lum b (bands 0..3 and 4..7), then each wheel as (direction a, direction b, saturation,
    /// luminance) for shadows, midtones, highlights and global, then (blending, balance, active, 0).
    pub fn rows(&self) -> [f32; ROW_FLOATS] {
        let mut r = [0.0f32; ROW_FLOATS];
        r[0..8].copy_from_slice(&self.hue);
        r[8..16].copy_from_slice(&self.sat);
        r[16..24].copy_from_slice(&self.lum);
        for z in 0..4 {
            let d = wheel_direction(self.wheel_hue[z]);
            r[24 + z * 4..28 + z * 4].copy_from_slice(&[d[0], d[1], self.wheel_sat[z], self.wheel_lum[z]]);
        }
        r[40] = self.blending;
        r[41] = self.balance;
        r[42] = self.active() as u8 as f32;
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 3], b: [f32; 3], e: f32) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < e)
    }

    const SAMPLES: [[f32; 3]; 8] = [[0.2, 0.05, 0.03], [0.5, 0.3, 0.1], [0.4, 0.4, 0.05], [0.1, 0.5, 0.1], [0.05, 0.4, 0.4], [0.05, 0.1, 0.6], [0.3, 0.05, 0.5], [0.5, 0.1, 0.4]];

    #[test]
    fn an_untouched_panel_is_the_identity_and_is_skipped() {
        let g = HslGrade::default();
        assert!(!g.active() && g.rows()[42] == 0.0);
        for c in SAMPLES {
            assert_eq!(g.apply(c), c);
        }
        // Blending and Balance alone change nothing without a wheel to blend.
        let b = HslGrade { blending: 0.9, balance: -0.7, ..HslGrade::default() };
        assert!(!b.active());
        // and the round trip through OKLab is exact enough to trust
        for c in SAMPLES {
            assert!(near(from_oklab(to_oklab(c)), c, 2e-4), "{c:?}");
        }
    }

    #[test]
    fn the_band_centres_are_the_hsv_colours_in_oklab_and_the_weights_sum_to_one() {
        let hsv = [[1.0, 0.0, 0.0], [1.0, 0.5, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [0.0, 0.0, 1.0], [0.5, 0.0, 1.0], [1.0, 0.0, 1.0]];
        let dec = |x: f32| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
        for (i, c) in hsv.iter().enumerate() {
            let lab = to_oklab([dec(c[0]), dec(c[1]), dec(c[2])]);
            let h = lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0);
            assert!((h - BAND_HUE_DEG[i]).abs() < 0.05, "{}: {h} vs {}", BANDS[i], BAND_HUE_DEG[i]);
            let w = band_weights(BAND_HUE_DEG[i]);
            assert!((w[i] - 1.0).abs() < 1e-5, "a band's centre is all that band: {w:?}");
        }
        for deg in (0..360).step_by(7) {
            let w = band_weights(deg as f32);
            assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-5 && w.iter().all(|x| *x >= 0.0), "{deg}: {w:?}");
        }
        // halfway between two centres the two bands share equally
        let mid = (BAND_HUE_DEG[1] + BAND_HUE_DEG[2]) / 2.0;
        let w = band_weights(mid);
        assert!((w[1] - 0.5).abs() < 1e-4 && (w[2] - 0.5).abs() < 1e-4, "{w:?}");
        // across the wrap (magenta to red)
        let w = band_weights(((BAND_HUE_DEG[7] + BAND_HUE_DEG[0] + 360.0) / 2.0) % 360.0);
        assert!((w[7] - 0.5).abs() < 1e-4 && (w[0] - 0.5).abs() < 1e-4, "{w:?}");
    }

    fn chroma_of(c: [f32; 3]) -> f32 {
        let l = to_oklab(c);
        l[1].hypot(l[2])
    }

    #[test]
    fn a_band_moves_only_its_own_colour_and_not_a_grey() {
        // Green saturation -100 takes the chroma out of the green, leaves the red alone, and a grey stays a grey.
        let mut g = HslGrade::default();
        g.sat[3] = -1.0;
        let green = [0.1, 0.5, 0.1];
        let red = [0.5, 0.05, 0.03];
        let grey = [0.3, 0.3, 0.3];
        assert!(chroma_of(g.apply(green)) < 0.1 * chroma_of(green) + 0.01, "the green is nearly grey: {:?}", g.apply(green));
        assert!(near(g.apply(red), red, 0.02), "the red is nearly unchanged");
        assert!(near(g.apply(grey), grey, 1e-4));
        // Saturation +100 doubles a band's chroma at its centre.
        let mut g = HslGrade::default();
        g.sat[3] = 1.0;
        let soft_green = [0.25, 0.4, 0.22]; // not so saturated that doubling it leaves the gamut
        let c2 = chroma_of(g.apply(soft_green));
        assert!((c2 / chroma_of(soft_green) - 2.0).abs() < 0.15, "{}", c2 / chroma_of(soft_green));
        // Hue +100 on red turns it toward orange (OKLab hue up by HUE_SHIFT_DEG), keeping its chroma and lightness.
        let mut g = HslGrade::default();
        g.hue[0] = 1.0;
        let c = [0.45, 0.2, 0.19]; // a red that stays inside the gamut when its hue turns
        let (a, b) = (to_oklab(c), to_oklab(g.apply(c)));
        let dh = (b[2].atan2(b[1]) - a[2].atan2(a[1])).to_degrees();
        assert!(dh > 0.5 * HUE_SHIFT_DEG && dh < 1.2 * HUE_SHIFT_DEG, "red moved by {dh} degrees");
        assert!((a[0] - b[0]).abs() < 0.02 && (a[1].hypot(a[2]) - b[1].hypot(b[2])).abs() < 0.02);
        // Luminance -100 on blue darkens the blue by about LUM_STOPS stops and does not touch a grey.
        let mut g = HslGrade::default();
        g.lum[5] = -1.0;
        let blue = [0.05, 0.1, 0.6];
        let out = g.apply(blue);
        let ratio = (out[2] / blue[2]).log2();
        assert!((ratio + LUM_STOPS).abs() < 0.1, "{ratio} stops");
        assert!(near(g.apply([0.4, 0.4, 0.4]), [0.4, 0.4, 0.4], 1e-4));
    }

    #[test]
    fn the_wheels_tint_their_own_range_and_blending_and_balance_move_the_ranges() {
        let dark = [0.01, 0.01, 0.01];
        let mid = [0.18, 0.18, 0.18];
        let bright = [0.85, 0.85, 0.85];
        // A red shadow wheel at Saturation 100 tints the dark, leaves the bright almost alone.
        let mut g = HslGrade::default();
        g.wheel_hue[0] = 0.0;
        g.wheel_sat[0] = 1.0;
        let (t_dark, t_bright) = (g.apply(dark), g.apply(bright));
        assert!(t_dark[0] > t_dark[1] + 0.005, "the shadow is red now: {t_dark:?}");
        assert!(chroma_of(t_dark) > 0.05 && chroma_of(t_bright) < 0.01, "{} {}", chroma_of(t_dark), chroma_of(t_bright));
        // The same on the highlights wheel reverses it.
        let mut g = HslGrade::default();
        g.wheel_hue[2] = 0.0;
        g.wheel_sat[2] = 1.0;
        assert!(chroma_of(g.apply(bright)) > 0.05 && chroma_of(g.apply(dark)) < 0.01);
        // The global wheel tints everything.
        let mut g = HslGrade::default();
        g.wheel_hue[3] = 240.0;
        g.wheel_sat[3] = 0.5;
        for c in [dark, mid, bright] {
            let o = g.apply(c);
            assert!(o[2] > o[0], "{o:?} is bluish");
        }
        // Zone weights sum to one, and Balance toward highlights widens the highlight range (more of mid grey is a highlight).
        let l = to_oklab(mid)[0];
        let (neutral, up) = (HslGrade::default(), HslGrade { balance: 1.0, ..HslGrade::default() });
        assert!((neutral.zone_weights(l).iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert!(up.zone_weights(l)[2] > neutral.zone_weights(l)[2], "{:?} vs {:?}", up.zone_weights(l), neutral.zone_weights(l));
        // Blending 100 overlaps the ranges more than Blending 0: at the boundary the midtone share is bigger when blended... at a lightness well inside
        // the midtones, an unblended range is purely mid and a blended one has some shadow and highlight in it.
        let (sharp, soft) = (HslGrade { blending: 0.0, ..HslGrade::default() }, HslGrade { blending: 1.0, ..HslGrade::default() });
        let inside = 0.55;
        assert!(sharp.zone_weights(inside)[1] > 0.99 && soft.zone_weights(inside)[1] < 0.95, "{:?} {:?}", sharp.zone_weights(inside), soft.zone_weights(inside));
    }

    #[test]
    fn the_uniform_rows_carry_the_panel() {
        let mut g = HslGrade::default();
        g.hue[0] = 0.5;
        g.sat[5] = -0.25;
        g.lum[7] = 1.0;
        g.wheel_hue[1] = 120.0;
        g.wheel_sat[1] = 0.4;
        g.wheel_lum[1] = -0.3;
        g.blending = 0.8;
        g.balance = -0.2;
        let r = g.rows();
        assert_eq!((r[0], r[8 + 5], r[16 + 7]), (0.5, -0.25, 1.0));
        let d = wheel_direction(120.0);
        assert_eq!((r[28], r[29], r[30], r[31]), (d[0], d[1], 0.4, -0.3));
        assert_eq!((r[40], r[41], r[42]), (0.8, -0.2, 1.0));
        assert_eq!(r.len(), ROW_FLOATS);
    }

    /// The shader's constants are the ones above.
    #[test]
    fn the_shader_constants_match() {
        let src = include_str!("shaders/pipeline_common.wgsl");
        let num = |name: &str| -> f32 {
            let at = src.find(&format!("const {name} = ")).unwrap_or_else(|| panic!("{name} is not in the shader"));
            src[at..].split('=').nth(1).unwrap().split(';').next().unwrap().trim().parse().unwrap()
        };
        assert_eq!(num("HSL_HUE_SHIFT_DEG"), HUE_SHIFT_DEG);
        assert_eq!(num("HSL_LUM_STOPS"), LUM_STOPS);
        assert_eq!(num("GRADE_TINT_CHROMA"), TINT_CHROMA);
        assert_eq!(num("GRADE_LUM_LIFT"), LUM_LIFT);
        assert_eq!(num("GRADE_EDGE_SHADOW"), EDGE_SHADOW);
        assert_eq!(num("GRADE_EDGE_HIGHLIGHT"), EDGE_HIGHLIGHT);
        assert_eq!(num("GRADE_BALANCE_SHIFT"), BALANCE_SHIFT);
        assert_eq!(num("GRADE_FADE_MIN"), FADE_MIN);
        assert_eq!(num("GRADE_FADE_MAX"), FADE_MAX);
        assert_eq!(num("HSL_GATE_LO"), GATE_LO);
        assert_eq!(num("HSL_GATE_HI"), GATE_HI);
        let at = src.find("var<private> HSL_BAND_HUE").expect("the band centres");
        let list = &src[at..];
        let list = &list[list.find("array<f32, 8>(").unwrap() + "array<f32, 8>(".len()..];
        let vals: Vec<f32> = list[..list.find(')').unwrap()].split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect();
        assert_eq!(vals, BAND_HUE_DEG.to_vec());
    }
}

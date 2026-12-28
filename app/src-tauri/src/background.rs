//! The app's background colour (#1185, JW 2026-12-27): `app.background.set {color}`, the palette's `/background` and `/bg`.
//!
//! The colour given is exactly what shows behind the photos in the Library (`--panel`). The other surfaces take its tint and keep the app's own steps in
//! lightness from it, worked out in OKLab by [`surfaces`]. With no colour chosen nothing is overridden: the page's stylesheet and the display pass keep
//! their own values.

use serde_json::{json, Map, Value};
use storylight_catalog::Catalog;

/// The fact published after it, with the command's reply.
pub const CHANGED: &str = "app.background.changed";
/// The catalog's meta row: the chosen colour, or empty.
pub(crate) const KEY: &str = "background_color";
/// The app's own surfaces, by CSS custom property (ui/index.html; a test holds the two together). `develop` is the display pass's surround, which is not CSS.
const DEFAULTS: [(&str, [u8; 3]); 8] = [
    ("bg", [0x1c, 0x1c, 0x1f]),
    ("panel", [0x24, 0x24, 0x28]),
    ("raised", [0x2b, 0x2b, 0x30]),
    ("line", [0x33, 0x33, 0x38]),
    ("choice-quiet-bg", [0x20, 0x20, 0x23]),
    ("choice-quiet-line", [0x2c, 0x2c, 0x30]),
    ("behind-photo", [0x3a, 0x3a, 0x3e]),
    ("develop", [0x42, 0x42, 0x46]),
];
/// The text the surfaces are read against (`--text`), and the least contrast it may have with the lightest of them.
const TEXT: [u8; 3] = [0xd8, 0xd6, 0xd2];
const LEAST_CONTRAST: f64 = 4.5;

/// `#RRGGBB` or `#RGB`, the `#` optional.
pub fn parse(text: &str) -> Option<[u8; 3]> {
    let t = text.trim();
    let t = t.strip_prefix('#').unwrap_or(t);
    if !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |s: &str| u8::from_str_radix(s, 16).ok();
    match t.len() {
        6 => Some([byte(&t[0..2])?, byte(&t[2..4])?, byte(&t[4..6])?]),
        3 => Some([byte(&t[0..1])? * 17, byte(&t[1..2])? * 17, byte(&t[2..3])? * 17]),
        _ => None,
    }
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// An sRGB byte as linear light.
pub fn linear(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn encode(l: f64) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let c = if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0).round() as u8
}

/// sRGB to OKLab (Ottosson): L, a, b.
fn oklab(rgb: [u8; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(linear);
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    ]
}

fn srgb([lightness, a, b]: [f64; 3]) -> [u8; 3] {
    let cube = |x: f64| x * x * x;
    let l = cube(lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b);
    let m = cube(lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b);
    let s = cube(lightness - 0.089_484_177_5 * a - 1.291_485_548_0 * b);
    [
        encode(4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s),
        encode(-1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s),
        encode(-0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s),
    ]
}

/// Every surface for the chosen `panel` colour, in [`DEFAULTS`]' order: its tint, at the app's own steps from it. `panel` itself is untouched.
pub fn surfaces(panel: [u8; 3]) -> [(&'static str, [u8; 3]); 8] {
    let chosen = oklab(panel);
    let own = oklab(DEFAULTS[1].1);
    DEFAULTS.map(|(name, default)| {
        // the app's own step from its panel, in lightness and in the little its tint differs, so its own colour gives its own surfaces
        let step = oklab(default);
        let shown = if name == "panel" { panel } else { srgb([0, 1, 2].map(|i| chosen[i] + step[i] - own[i])) };
        (name, shown)
    })
}

/// WCAG's relative luminance.
fn luminance(rgb: [u8; 3]) -> f64 {
    let [r, g, b] = rgb.map(linear);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The reply for a stored or asked colour: `{color, surfaces}`, both null for the app's own. Err: not a colour, or too light to read the text on.
pub fn reply(text: Option<&str>) -> Result<Value, String> {
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
        return Ok(json!({ "color": null, "surfaces": null }));
    };
    let rgb = parse(text).ok_or("background takes a colour as #RRGGBB or #RGB")?;
    let all = surfaces(rgb);
    let lightest = all.iter().map(|&(_, c)| luminance(c)).fold(0.0, f64::max);
    if (luminance(TEXT) + 0.05) / (lightest + 0.05) < LEAST_CONTRAST {
        return Err(format!("{} is too light to read the text on: try a darker colour", hex(rgb)));
    }
    let map: Map<String, Value> = all.iter().map(|&(name, c)| (name.to_string(), json!(hex(c)))).collect();
    Ok(json!({ "color": hex(rgb), "surfaces": map }))
}

/// The colour in use, for the page at start. A stored value that no longer passes is the app's own.
pub fn current(cat: &Catalog) -> Result<Value, String> {
    let stored = cat.meta_get(KEY).map_err(|e| e.to_string())?;
    reply(stored.as_deref()).or_else(|_| reply(None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::saves::background_set as set;

    #[test]
    fn the_forms_taken_and_refused() {
        for good in ["#192425", "192425", " #ABC ", "abc"] {
            assert!(parse(good).is_some(), "{good}");
        }
        assert_eq!(parse("#abc"), Some([0xaa, 0xbb, 0xcc]));
        for bad in ["", "#", "#12", "#1234", "#1234567", "green", "#12345g", "##123456", "+12345"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_typed_colour_is_the_panel_and_the_others_keep_their_order_in_lightness() {
        for chosen in [[0x19, 0x24, 0x25], [0x1a, 0x22, 0x38], [0x30, 0x30, 0x30]] {
            let all = surfaces(chosen);
            assert_eq!(all[1], ("panel", chosen));
            let light = |name: &str| oklab(all.iter().find(|s| s.0 == name).expect("surface").1)[0];
            let order = ["bg", "choice-quiet-bg", "panel", "raised", "choice-quiet-line", "line", "behind-photo", "develop"];
            for pair in order.windows(2) {
                assert!(light(pair[0]) < light(pair[1]), "{chosen:?}: {} is not darker than {}", pair[0], pair[1]);
            }
        }
    }

    #[test]
    fn the_surfaces_take_the_tint_and_a_grey_stays_grey() {
        for (name, [r, g, b]) in surfaces([0x30, 0x30, 0x30]) {
            assert!(r.abs_diff(g) <= 1 && g.abs_diff(b) <= 1, "{name}: {r} {g} {b}");
        }
        for (name, [r, g, _]) in surfaces([0x19, 0x2c, 0x1b]) {
            assert!(g > r, "{name}: a green stays green, {r} {g}");
        }
    }

    #[test]
    fn the_apps_own_panel_gives_back_exactly_the_apps_own_surfaces() {
        assert_eq!(surfaces(DEFAULTS[1].1), DEFAULTS);
    }

    #[test]
    fn a_colour_too_light_to_read_on_is_refused_and_no_colour_is_the_apps_own() {
        for light in ["#ffffff", "#808080", "#5a5a5a"] {
            assert!(reply(Some(light)).expect_err(light).contains("too light"), "{light}");
        }
        assert!(reply(Some("#3a3a3a")).is_ok());
        assert_eq!(reply(None).unwrap(), json!({ "color": null, "surfaces": null }));
    }

    #[test]
    fn the_defaults_are_the_stylesheets() {
        let page = include_str!("../../../ui/index.html");
        for (name, rgb) in DEFAULTS {
            if name != "develop" {
                assert!(page.contains(&format!("--{name}: {};", hex(rgb))), "{name}");
            }
        }
    }

    #[test]
    fn it_is_kept_and_a_refused_colour_changes_nothing() {
        let dir = std::env::temp_dir().join(format!("sl-background-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cat = Catalog::open_at(&dir.join("c.slcat"), None).unwrap().0;
        assert_eq!(set(&cat, &json!({ "color": "192425" })).unwrap()["color"], "#192425");
        assert_eq!(current(&cat).unwrap()["surfaces"]["panel"], "#192425");
        assert!(set(&cat, &json!({ "color": "#eeeeee" })).is_err() && set(&cat, &json!({})).is_err());
        assert_eq!(current(&cat).unwrap()["color"], "#192425");
        assert_eq!(set(&cat, &json!({ "color": null })).unwrap()["color"], Value::Null);
        assert_eq!(current(&cat).unwrap()["color"], Value::Null);
    }
}

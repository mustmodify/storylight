//! The Color Mixer's pies (#1081): how much of each of the eight colours the photo has.
//!
//! The GPU adds, per band, the weight the mixer would move each sampled pixel by (hue falloff times the chroma gate, 256 = a whole pixel) at the
//! colour as it enters the mixer, and the number of pixels it counted (the histogram read, asked with `bands`). This turns those nine counts into
//! the shares the page draws: a band's sum over the pixels, 0 to 1. The weights of one pixel add up to its gate, so the eight shares add up to the
//! colourful part of the photo and a grey photo is all zeros.

/// The eight shares from the read's nine counts (eight sums, then the pixels counted). No pixels counted: eight zeros.
pub fn shares(counts: &[u32; 9]) -> Vec<f32> {
    let n = counts[8] as f64;
    (0..8).map(|i| if n > 0.0 { (counts[i] as f64 / 256.0 / n) as f32 } else { 0.0 }).collect()
}

/// `develop.colormix.shares.get`: how much of each of the Color Mixer's eight colours the photo open in Develop has, 0 to 1 each (#1081): what the
/// page's pies show. One exact histogram read with the bands, asked of the render thread like the page's; the row waits for the answer on its own
/// thread (it is off the command lane), never on the lane or the render thread.
pub fn get() -> Result<serde_json::Value, String> {
    use tauri::Manager;
    let app = crate::tasks::app_handle().ok_or("the app is not ready")?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.state::<crate::AppState>().render.send(crate::render::Msg::Histogram { reply: tx, sampled: false, bands: true });
    let h = tauri::async_runtime::block_on(crate::render::await_reply("colormix shares", rx))?;
    let s = shares(&h.bands);
    let named: serde_json::Map<String, serde_json::Value> = BANDS.iter().zip(s).map(|(n, v)| ((*n).to_string(), serde_json::json!((v * 10000.0).round() / 10000.0))).collect();
    Ok(serde_json::json!({ "shares": named, "of": "the photo open in Develop, as it enters the Color Mixer (before the mixer's own sliders)" }))
}

/// The bands' names in the Color Mixer's order.
pub const BANDS: [&str; 8] = ["red", "orange", "yellow", "green", "aqua", "blue", "purple", "magenta"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_band_sum_over_the_pixels_is_its_share() {
        // 1000 pixels, 500 of them wholly in the sixth band (256 each)
        let mut c = [0u32; 9];
        c[5] = 500 * 256;
        c[8] = 1000;
        let s = shares(&c);
        assert_eq!(s.len(), 8);
        assert!((s[5] - 0.5).abs() < 1e-6 && s.iter().enumerate().all(|(i, v)| i == 5 || *v == 0.0), "{s:?}");
    }

    #[test]
    fn no_pixels_counted_is_all_zeros() {
        assert_eq!(shares(&[7; 9]).iter().copied().sum::<f32>() > 0.0, true, "pixels counted: shares");
        assert_eq!(shares(&[7, 7, 7, 7, 7, 7, 7, 7, 0]), vec![0.0; 8], "none counted");
    }
}

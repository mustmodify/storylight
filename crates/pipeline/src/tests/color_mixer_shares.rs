//! #1081: the Color Mixer's pies. A histogram read asked for the bands sums, per band, the weight the mixer would move each pixel by, measured on
//! the colour as it enters the mixer.

use super::*;

const SIDE: u32 = 128;

/// A picture of flat colour areas: `paint(x, y)` is the sRGB8 colour of pixel (x, y).
fn frame(paint: impl Fn(u32, u32) -> [u8; 3]) -> DecodedImage {
    let mut px = vec![255u8; (SIDE * SIDE * 4) as usize];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let i = ((y * SIDE + x) * 4) as usize;
            px[i..i + 3].copy_from_slice(&paint(x, y));
        }
    }
    DecodedImage { samples: Samples::Rgba8(px), w: SIDE, h: SIDE, full_w: SIDE, full_h: SIDE, orientation: 1, decode_ms: 0.0 }
}

const BLUE: [u8; 3] = [0, 0, 255];
const ORANGE: [u8; 3] = [255, 128, 0];
const GREY: [u8; 3] = [128, 128, 128];

/// The eight band shares (0..1) of what the viewport shows, as the page asks for them: an exact read with the bands.
fn shares(vp: &mut Viewport) -> [f32; 8] {
    let mut tries = 0;
    loop {
        let (tx, rx) = std::sync::mpsc::channel();
        match vp.histogram_start(false, true, Box::new(move |r| { let _ = tx.send(r); })) {
            Ok(()) => {
                let h = rx.recv().expect("the read comes back").expect("the read worked");
                let n = h.bands[8].max(1) as f64;
                return std::array::from_fn(|i| (h.bands[i] as f64 / 256.0 / n) as f32);
            }
            Err(e) => {
                tries += 1;
                assert!(tries < 200, "the histogram never came ready: {e}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}

/// A viewport with a window: only those have the histogram pass.
fn open(img: &DecodedImage) -> Option<TestViewport> {
    let Some(mut vp) = test_viewport(SIDE, SIDE) else {
        crate::tests::no_gpu("GPU window");
        return None;
    };
    vp.load_decoded_image(img).expect("load");
    vp.params = PipelineParams::default();
    Some(vp)
}

const RED: usize = 0;
const ORANGE_BAND: usize = 1;
const BLUE_BAND: usize = 5;

/// Half blue, half grey: Blue is half the photo, every other colour under 1 %.
#[test]
fn a_half_blue_half_grey_photo_is_half_blue_and_nothing_else() {
    let Some(mut vp) = open(&frame(|x, _| if x < SIDE / 2 { BLUE } else { GREY })) else { return };
    let s = shares(&mut vp);
    assert!((s[BLUE_BAND] - 0.5).abs() < 0.02, "Blue's share is {:.3}, want 0.5: {s:?}", s[BLUE_BAND]);
    for (i, v) in s.iter().enumerate() {
        assert!(i == BLUE_BAND || *v < 0.01, "band {i} has {v:.3}: {s:?}");
    }
}

/// Half blue, a quarter orange, a quarter grey: Orange has half of Blue's.
#[test]
fn a_quarter_orange_is_half_of_a_half_blue() {
    let Some(mut vp) = open(&frame(|x, y| if x < SIDE / 2 { BLUE } else if y < SIDE / 2 { ORANGE } else { GREY })) else { return };
    let s = shares(&mut vp);
    assert!(s[BLUE_BAND] > 0.0 && (s[ORANGE_BAND] / s[BLUE_BAND] - 0.5).abs() < 0.06, "Orange {:.3} against Blue {:.3}: {s:?}", s[ORANGE_BAND], s[BLUE_BAND]);
}

/// A grey photo has no colour in any band.
#[test]
fn a_grey_photo_has_no_share_in_any_band() {
    let Some(mut vp) = open(&frame(|_, _| GREY)) else { return };
    let s = shares(&mut vp);
    assert!(s.iter().all(|v| *v < 0.005), "{s:?}");
}

/// The pies are measured before the mixer: dragging a band's own sliders changes nothing; a white-balance change does.
#[test]
fn the_mixers_own_sliders_do_not_change_the_shares_and_white_balance_does() {
    let Some(mut vp) = open(&frame(|x, y| if x < SIDE / 2 { BLUE } else if y < SIDE / 2 { ORANGE } else { GREY })) else { return };
    let before = shares(&mut vp);
    vp.params.hsl_hue[ORANGE_BAND] = 0.8;
    vp.params.hsl_sat[BLUE_BAND] = -0.9;
    vp.params.hsl_lum[RED] = 0.5;
    let moved = shares(&mut vp);
    for i in 0..8 {
        assert!((before[i] - moved[i]).abs() < 0.002, "band {i}: {:.4} -> {:.4} after the mixer's own sliders", before[i], moved[i]);
    }
    vp.params.temp = 0.8;
    let warmer = shares(&mut vp);
    let most = (0..8).map(|i| (before[i] - warmer[i]).abs()).fold(0.0f32, f32::max);
    assert!(most > 0.02, "a white-balance change moved no band by 2 %: {before:?} -> {warmer:?}");
}

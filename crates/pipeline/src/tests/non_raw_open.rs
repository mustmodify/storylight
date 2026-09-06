//! Opening a non-raw image (JPEG/TIFF/PNG): the CPU decode, then the upload in
//! a real `Viewport`.

use super::*;

/// A JPEG file `w`×`h` whose EXIF says `orientation`: the image crate's JPEG
/// with an APP1 (Exif) segment spliced in right after the start-of-image marker.
fn jpeg_with_orientation(path: &Path, w: u32, h: u32, orientation: u16) {
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::new(w, h))
        .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
        .unwrap();
    // Big-endian TIFF with one IFD of one entry: Orientation (0x0112), SHORT.
    let mut tiff = b"MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
    tiff.extend_from_slice(&orientation.to_be_bytes());
    tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let mut app1 = vec![0xFF, 0xE1];
    app1.extend_from_slice(&((2 + 6 + tiff.len()) as u16).to_be_bytes());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);
    jpeg.splice(2..2, app1);
    std::fs::write(path, jpeg).unwrap();
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("sl-non-raw-open-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// #335: a portrait phone JPEG says "turn me a quarter" in its EXIF. The
/// decode records the orientation it is given and leaves the pixels as stored
/// (the shader turns them: turning them here too would turn them twice), and
/// the viewport carries it.
#[test]
fn a_portrait_jpeg_opens_turned_once() {
    let dir = scratch("turned");
    let path = dir.join("portrait.jpg");
    jpeg_with_orientation(&path, 16, 8, 6);
    let d = Viewport::decode_rgb_image(&path, 6).expect("decode");
    assert_eq!((d.w, d.h, d.orientation), (16, 8, 6), "the pixels stay 16 wide; the orientation is recorded");
    assert_eq!(d.bytes(), 16 * 8 * 4, "RGBA, 8 bits a channel");

    let Some(mut vp) = test_viewport(64, 64) else {
        eprintln!("skipping: no GPU window");
        return;
    };
    let stats = vp.load_decoded_image(&d).expect("load");
    assert_eq!(stats.orientation, 6, "the orientation reaches the viewport's stats");
    assert_eq!((stats.width, stats.height), (16, 8), "the texture is not turned a second time");
    assert_eq!((stats.full_width, stats.full_height), (16, 8), "the working texture is the whole image");
    assert_eq!(vp.image.as_ref().unwrap().orientation, 6, "...and the plane the shader draws");
    vp.render().expect("render");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The decode-ahead cache is bounded by the bytes a decode holds, so a raw
/// must report them: its Bayer plane (16 bits a photosite) and its look table
/// (32 bits a value), and a `Decoded` reports its raw's.
#[test]
fn a_raw_reports_the_bytes_it_holds() {
    let mut r = synthetic_raw(64);
    assert_eq!(r.bytes(), 64 * 64 * 2, "the Bayer plane");
    r.look_data = vec![0.0; 100];
    let held = 64 * 64 * 2 + 100 * 4;
    assert_eq!(r.bytes(), held, "plus the look table");
    assert_eq!(Decoded::Raw(std::sync::Arc::new(r)).bytes(), held, "a Decoded::Raw reports the raw's");
}

/// The 256-entry tables equal the formula, bit for bit, for every code in every
/// channel.
#[test]
fn the_srgb_tables_match_the_formula_for_every_code() {
    let to_linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let f16 = |x: f32| half::f16::from_f32(x).to_bits();
    // Every code in each channel, the others walking along so a mixed-up
    // channel shows.
    let px: Vec<u8> = (0..=255u8).flat_map(|v| [v, v.wrapping_add(85), v.wrapping_add(170), v]).collect();
    let lin = rgba8_to_linear_f16(&px);
    assert_eq!(lin.len(), px.len());
    for (p, l) in px.chunks_exact(4).zip(lin.chunks_exact(4)) {
        let want = [
            f16(to_linear(p[0] as f32 / 255.0)),
            f16(to_linear(p[1] as f32 / 255.0)),
            f16(to_linear(p[2] as f32 / 255.0)),
            f16(p[3] as f32 / 255.0),
        ];
        assert_eq!(l, want, "code {p:?}");
    }
}

/// What a 24 MP and a 45 MP JPEG cost to open: the decode (a blocking-pool
/// thread in the app) and the convert + upload + mip chain, which is what the
/// render thread is busy for. A number to read, not a check.
/// `cargo test -p storylight-pipeline --lib non_raw_open_timing -- --ignored --nocapture`
#[test]
#[ignore]
fn non_raw_open_timing() {
    let Some(mut vp) = test_viewport(64, 64) else {
        eprintln!("skipping: no GPU window");
        return;
    };
    let dir = scratch("timing");
    for (w, h) in [(6000u32, 4000u32), (8192, 5464)] {
        let path = dir.join(format!("{w}x{h}.jpg"));
        // Noise over a gradient, so the JPEG has real detail to decode.
        image::RgbImage::from_fn(w, h, |x, y| {
            let n = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)) >> 24;
            image::Rgb([(x * 255 / w) as u8 ^ n as u8 & 15, (y * 255 / h) as u8, n as u8])
        })
        .save(&path)
        .unwrap();
        let t = Instant::now();
        let d = Viewport::decode_rgb_image(&path, 1).expect("decode");
        let decode_wall = t.elapsed().as_secs_f32() * 1000.0;
        let Samples::Rgba8(px) = &d.samples;
        let t = Instant::now();
        let lin = rgba8_to_linear_f16(px);
        let convert_wall = t.elapsed().as_secs_f32() * 1000.0;
        drop(lin);
        let t = Instant::now();
        let stats = vp.load_decoded_image(&d).expect("load");
        let load_wall = t.elapsed().as_secs_f32() * 1000.0;
        println!(
            "{w}x{h} ({:.0} MP): decode {decode_wall:.0} ms (stats {:.0}) | render thread {load_wall:.0} ms = convert+upload {:.0} (the convert alone: {convert_wall:.0}) + mips {:.0} + rest {:.0}",
            (w as f32 * h as f32) / 1e6,
            stats.decode_ms,
            stats.upload_ms,
            stats.mipgen_ms,
            load_wall - stats.upload_ms - stats.mipgen_ms,
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

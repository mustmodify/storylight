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

/// A `max_side` no test image is over, for the ones not about shrinking.
const ROOMY: u32 = 16384;

/// #335: a portrait phone JPEG says "turn me a quarter" in its EXIF. The
/// decode records the orientation it is given and leaves the pixels as stored
/// (the shader turns them: turning them here too would turn them twice), and
/// the viewport carries it.
#[test]
fn a_portrait_jpeg_opens_turned_once() {
    let dir = scratch("turned");
    let path = dir.join("portrait.jpg");
    jpeg_with_orientation(&path, 16, 8, 6);
    let d = Viewport::decode_rgb_image(&path, 6, ROOMY, &CancelFlag::default()).expect("decode");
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

/// The decode store is bounded by the bytes a decode holds, so a raw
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

/// The working image as linear RGBA, read back from the GPU. The texture has
/// no COPY_SRC, so a compute pass copies it into a buffer.
fn working_image(vp: &Viewport) -> Vec<[f32; 4]> {
    let (device, queue) = (&vp.device, &vp.queue);
    let img = vp.image.as_ref().expect("an image is loaded");
    let (w, h) = (img.width, img.height);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("test-working-image"),
        source: wgpu::ShaderSource::Wgsl(
            "@group(0) @binding(0) var t: texture_2d<f32>;
             @group(0) @binding(1) var<storage, read_write> o: array<vec4<f32>>;
             @compute @workgroup_size(8, 8)
             fn main(@builtin(global_invocation_id) g: vec3<u32>) {
                 let d = textureDimensions(t);
                 if (g.x < d.x && g.y < d.y) { o[g.y * d.x + g.x] = textureLoad(t, g.xy, 0); }
             }"
            .into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("test-working-image"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let size = w as u64 * h as u64 * 16;
    let copy = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-working-image"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("test-working-image"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&img.view) },
            wgpu::BindGroupEntry { binding: 1, resource: copy.as_entire_binding() },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
    }
    encoder.copy_buffer_to_buffer(&copy, 0, &readback, 0, size);
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map readback"));
    device.poll(wgpu::PollType::Wait).expect("poll");
    let floats = bytemuck::cast_slice::<u8, f32>(&slice.get_mapped_range()[..]).to_vec();
    floats.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect()
}

/// #347: a 16-bit file keeps its 16 bits. A ramp that climbs one code per
/// pixel from 0x4000 spans only 17 of the 8-bit codes, so cutting it to 8 bits
/// leaves 17 distinct linear values and a staircase once Exposure lifts it;
/// kept at 16 bits it has hundreds (the working image is f16, 11 bits of
/// precision here) and rises in steps under one display code. The same ramp
/// saved as 8 bits is the control: it shows the staircase.
#[test]
fn a_16_bit_png_keeps_its_bits_through_the_open() {
    let Some(mut vp) = test_viewport(64, 64) else {
        eprintln!("skipping: no GPU window");
        return;
    };
    let dir = scratch("sixteen");
    let ramp16 = |x: u32| 0x4000 + x as u16;
    let ramp8 = |x: u32| (ramp16(x) as f32 / 257.0).round() as u8;
    let (path16, path8) = (dir.join("ramp16.png"), dir.join("ramp8.png"));
    image::ImageBuffer::<image::Rgb<u16>, _>::from_fn(4096, 1, |x, _| image::Rgb([ramp16(x); 3])).save(&path16).unwrap();
    image::RgbImage::from_fn(4096, 1, |x, _| image::Rgb([ramp8(x); 3])).save(&path8).unwrap();

    // The red channel as linear light, and the largest step between neighbours
    // once Exposure +2 has lifted it, in display codes (sRGB x 255).
    let mut open = |path: &Path| -> (usize, f32) {
        let d = Viewport::decode_rgb_image(path, 1, ROOMY, &CancelFlag::default()).expect("decode");
        vp.load_decoded_image(&d).expect("load");
        let rgb: Vec<[f32; 3]> = working_image(&vp).iter().map(|p| [p[0], p[1], p[2]]).collect();
        let mut distinct: Vec<u32> = rgb.iter().map(|p| p[0].to_bits()).collect();
        distinct.sort_unstable();
        distinct.dedup();
        let lifted = render_rgb_ev(&vp.device, &vp.queue, &rgb, 4096, 1, [0.0; 4], 0, 2.0);
        let code = |v: f32| 255.0 * if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        let step = lifted.windows(2).map(|p| (code(p[1][0]) - code(p[0][0])).abs()).fold(0.0, f32::max);
        (distinct.len(), step)
    };
    let (distinct8, step8) = open(&path8);
    let (distinct16, step16) = open(&path16);
    println!("8-bit control: {distinct8} distinct values, largest step {step8:.2}; 16-bit: {distinct16}, {step16:.2}");
    assert!(step8 >= 1.5, "the control shows the staircase: {step8}");
    assert!(distinct16 >= 400, "the 16-bit ramp keeps its fine steps: {distinct16} distinct values");
    assert!(step16 < 1.0, "and lifted by two stops it climbs in steps under one display code: {step16}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every code of both depths, in each colour channel and in alpha, comes out of
/// the GPU convert as the sRGB formula says, within one f16 step of it. Each
/// image is more than one upload band (8 MiB), so a band that lands on the
/// wrong rows shows too.
#[test]
fn every_code_converts_to_the_srgb_formula_across_upload_bands() {
    let Some(mut vp) = test_viewport(64, 64) else {
        eprintln!("skipping: no GPU window");
        return;
    };
    let to_linear = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let f16 = |x: f32| half::f16::from_f32(x).to_bits() as i32;
    // The code of each channel of each pixel, row by row, then the samples
    // that carry them, and the most a channel can hold. The channels differ,
    // so a mixed-up one shows.
    let (w8, h8) = (2048u32, 1100u32);
    let codes8: Vec<[u32; 4]> = (0..h8)
        .flat_map(|y| (0..w8).map(move |x| [(x ^ y) & 255, y & 255, x & 255, (x + 3 * y) & 255]))
        .collect();
    let (w16, h16) = (1100u32, 1000u32);
    // 1.1 million pixels, so each channel (an odd multiple of the pixel's
    // number, mod 65536) takes every one of the 65536 codes.
    let codes16: Vec<[u32; 4]> = (0..h16)
        .flat_map(|y| {
            (0..w16).map(move |x| {
                let i = y * w16 + x;
                [i & 0xFFFF, !i & 0xFFFF, (i * 7) & 0xFFFF, (i * 11 + 5) & 0xFFFF]
            })
        })
        .collect();
    let samples8 = Samples::Rgba8(codes8.iter().flatten().map(|&c| c as u8).collect());
    let samples16 = Samples::Rgba16(codes16.iter().flatten().map(|&c| c as u16).collect());
    for (depth, samples, (w, h), codes, top) in
        [(8, samples8, (w8, h8), codes8, 255.0), (16, samples16, (w16, h16), codes16, 65535.0)]
    {
        for k in 0..4 {
            let mut seen: Vec<u32> = codes.iter().map(|c| c[k]).collect();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen.len(), top as usize + 1, "{depth}-bit channel {k} takes every code");
        }
        let d = DecodedImage { samples, w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 };
        vp.load_decoded_image(&d).expect("load");
        let got = working_image(&vp);
        assert_eq!(got.len(), codes.len());
        let mut worst = 0;
        for (i, (g, c)) in got.iter().zip(&codes).enumerate() {
            let want = [to_linear(c[0] as f32 / top), to_linear(c[1] as f32 / top), to_linear(c[2] as f32 / top), c[3] as f32 / top];
            for k in 0..4 {
                let off = (f16(g[k]) - f16(want[k])).abs();
                worst = worst.max(off);
                assert!(
                    off <= 1,
                    "{depth}-bit pixel ({}, {}) channel {k}: code {} gives {} where the formula says {}",
                    i as u32 % w,
                    i as u32 / w,
                    c[k],
                    g[k],
                    want[k]
                );
            }
        }
        println!("{depth}-bit: {} pixels, every channel within {worst} f16 step(s) of the formula", got.len());
    }
}

/// What the decode makes of a file: a 16-bit one stays 16-bit (grey too), an
/// 8-bit one 8-bit; one with a side over `max_side` is shrunk to it with its
/// shape kept, in its own depth, and still says how big the file is.
#[test]
fn the_decode_keeps_the_depth_and_shrinks_to_fit() {
    let dir = scratch("decode");
    let decode =
        |name: &str, max_side: u32| Viewport::decode_rgb_image(&dir.join(name), 1, max_side, &CancelFlag::default()).expect("decode");
    image::ImageBuffer::<image::Rgb<u16>, _>::from_fn(8, 4, |x, _| image::Rgb([x as u16 * 9000, 1, 65535])).save(dir.join("deep.png")).unwrap();
    image::ImageBuffer::<image::Luma<u16>, _>::from_fn(8, 4, |x, _| image::Luma([x as u16 * 9000])).save(dir.join("grey16.png")).unwrap();
    image::RgbImage::new(8, 4).save(dir.join("plain.png")).unwrap();
    image::RgbImage::new(400, 200).save(dir.join("landscape.png")).unwrap();
    image::RgbImage::new(150, 600).save(dir.join("portrait.png")).unwrap();
    image::ImageBuffer::<image::Rgb<u16>, _>::new(400, 200).save(dir.join("deep-wide.png")).unwrap();

    let d = decode("deep.png", ROOMY);
    let Samples::Rgba16(px) = &d.samples else { panic!("a 16-bit file is 16-bit samples") };
    assert_eq!(&px[7 * 4..8 * 4], [63000, 1, 65535, 65535], "its codes as stored, opaque");
    assert_eq!(d.bytes(), 8 * 4 * 8);
    let grey = decode("grey16.png", ROOMY);
    let Samples::Rgba16(px) = &grey.samples else { panic!("so is a grey one") };
    assert_eq!(&px[7 * 4..8 * 4], [63000, 63000, 63000, 65535], "grey on all three");
    assert!(matches!(decode("plain.png", ROOMY).samples, Samples::Rgba8(_)), "an 8-bit file stays 8-bit");

    let d = decode("plain.png", ROOMY);
    assert_eq!((d.w, d.h, d.full_w, d.full_h), (8, 4, 8, 4), "a file that fits is left alone");
    let d = decode("landscape.png", 400);
    assert_eq!((d.w, d.h), (400, 200), "also at exactly the limit");
    let d = decode("landscape.png", 100);
    assert_eq!((d.w, d.h, d.full_w, d.full_h), (100, 50, 400, 200), "shrunk, keeping its shape");
    assert_eq!(d.bytes(), 100 * 50 * 4);
    let d = decode("portrait.png", 100);
    assert_eq!((d.w, d.h, d.full_w, d.full_h), (25, 100, 150, 600), "the longer side is held to the limit");
    let d = decode("deep-wide.png", 100);
    assert_eq!((d.w, d.h, d.full_w, d.full_h), (100, 50, 400, 200));
    assert!(matches!(d.samples, Samples::Rgba16(_)), "and a shrunk 16-bit file is still 16-bit");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A float TIFF (an HDR export) is taken as 0..1 from black to white: what lies
/// outside is clamped, the rest keeps 16 bits, and a NaN is white (as the image
/// crate maps it). With or without an alpha channel, which is kept.
#[test]
fn a_float_tiff_is_clamped_to_16_bit_samples() {
    let dir = scratch("float");
    let decode = |name: &str| Viewport::decode_rgb_image(&dir.join(name), 1, ROOMY, &CancelFlag::default()).expect("decode");
    let rgb = image::Rgb32FImage::from_raw(3, 1, vec![2.0, 0.5, -1.0, f32::NAN, 0.25, 1.0, 0.0, 7.0, 0.75]).unwrap();
    image::DynamicImage::ImageRgb32F(rgb).save(dir.join("hdr.tif")).unwrap();
    let rgba = image::Rgba32FImage::from_raw(1, 1, vec![0.0, 1.5, 0.5, 0.5]).unwrap();
    image::DynamicImage::ImageRgba32F(rgba).save(dir.join("hdr-alpha.tif")).unwrap();

    let d = decode("hdr.tif");
    let Samples::Rgba16(px) = &d.samples else { panic!("a float file is 16-bit samples") };
    assert_eq!(
        px[..],
        [65535, 32768, 0, 65535, 65535, 16384, 65535, 65535, 0, 65535, 49151, 65535],
        "above 1 is white, below 0 black, in between 16 bits of it, NaN white, all opaque"
    );
    let d = decode("hdr-alpha.tif");
    let Samples::Rgba16(px) = &d.samples else { panic!("so is one with alpha") };
    assert_eq!(px[..], [0, 65535, 32768, 32768], "alpha is converted like the colour");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The codec is the file's extension's, as `image::open` picked it, not what
/// the content looks like: a PNG named .jpg is a broken JPEG.
#[test]
fn the_codec_follows_the_extension_not_the_content() {
    let dir = scratch("extension");
    let path = dir.join("png-in-disguise.jpg");
    image::RgbImage::new(8, 4).save_with_format(&path, image::ImageFormat::Png).unwrap();
    assert!(Viewport::decode_rgb_image(&path, 1, ROOMY, &CancelFlag::default()).is_err(), "decoded as the PNG it is");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A PNG that is only a header: it says it is `w`×`h` pixels of 8-bit RGB, and
/// that is enough to say what decoding it would cost; there is nothing to decode.
fn png_header_only(w: u32, h: u32) -> Vec<u8> {
    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut crc = !0u32;
        for &b in kind.iter().chain(data) {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            }
        }
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&(!crc).to_be_bytes());
        out
    }
    let mut ihdr = [w.to_be_bytes(), h.to_be_bytes()].concat();
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8 bits, RGB, the standard methods, no interlace
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(chunk(b"IHDR", &ihdr));
    png.extend(chunk(b"IDAT", &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]));
    png.extend(chunk(b"IEND", &[]));
    png
}

/// A file that would decode to over a gigabyte is refused from its header,
/// before anything is allocated for it, with a message that says why.
#[test]
fn a_file_that_would_decode_to_over_a_gigabyte_is_refused_from_its_header() {
    let dir = scratch("huge");
    let path = dir.join("huge.png");
    std::fs::write(&path, png_header_only(40_000, 40_000)).unwrap(); // 4.8 GB as 8-bit RGB
    let e = Viewport::decode_rgb_image(&path, 1, ROOMY, &CancelFlag::default()).err().expect("refused");
    assert!(format!("{e:#}").contains("40000x40000 is too large to open"), "{e:#}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A one-pixel PNG whose embedded profile is `size` zero bytes: a few KB on
/// disk that the decoder inflates to `size` when it reads the profile.
fn png_with_profile(size: usize) -> Vec<u8> {
    use image::ImageEncoder;
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder.set_icc_profile(vec![0; size]).expect("the PNG encoder keeps a profile");
    encoder.write_image(&[0, 0, 0], 1, 1, image::ExtendedColorType::Rgb8).unwrap();
    png
}

/// A one-pixel grey TIFF (big-endian, uncompressed) whose only strip says it
/// is `strip_bytes` long; the pixel's one byte is all the file holds.
fn tiff_with_strip_claim(strip_bytes: u32) -> Vec<u8> {
    let entry = |tag: u16, kind: u16, value: [u8; 4]| {
        let mut e = tag.to_be_bytes().to_vec();
        e.extend_from_slice(&kind.to_be_bytes());
        e.extend_from_slice(&1u32.to_be_bytes()); // one value
        e.extend_from_slice(&value);
        e
    };
    let short = |tag: u16, v: u16| entry(tag, 3, [(v >> 8) as u8, v as u8, 0, 0]);
    let long = |tag: u16, v: u32| entry(tag, 4, v.to_be_bytes());
    let pixel_at = 8 + 2 + 9 * 12 + 4; // after the header, the nine entries and the end of the IFD chain
    let entries = [
        short(256, 1),          // width
        short(257, 1),          // height
        short(258, 8),          // bits a sample
        short(259, 1),          // no compression
        short(262, 1),          // black is zero
        long(273, pixel_at),    // strip offset
        short(277, 1),          // samples a pixel
        short(278, 1),          // rows a strip
        long(279, strip_bytes), // strip byte count
    ];
    let mut tiff = b"MM\0\x2A\0\0\0\x08".to_vec();
    tiff.extend_from_slice(&(entries.len() as u16).to_be_bytes());
    tiff.extend(entries.concat());
    tiff.extend_from_slice(&[0; 4]); // no next IFD
    tiff.push(0x80); // the pixel
    tiff
}

/// #347: the codecs decode under a finite allocation limit, not none, so a
/// poisoned file cannot make them allocate until the process aborts (which
/// `catch_unwind` cannot catch). The limit is half as much again as the pixels
/// a file may decode to: 1.5 MiB for the 1 MiB used here. A PNG profile that
/// would inflate to 16 MiB is left unread (the PNG crate drops a profile it
/// cannot read, and the open goes on); one within the limit is the control.
#[test]
fn a_png_profile_that_inflates_past_the_limit_is_left_unread() {
    use image::ImageDecoder;
    let dir = scratch("bomb");
    let profile = |name: &str, size: usize| {
        let path = dir.join(name);
        std::fs::write(&path, png_with_profile(size)).unwrap();
        Viewport::open_decoder(&path, 1 << 20).expect("opens").icc_profile().expect("asks for the profile")
    };
    assert_eq!(profile("small.png", 1000).map(|p| p.len()), Some(1000), "a profile within the limit is read");
    assert_eq!(profile("bomb.png", 16 << 20).map(|p| p.len()), None, "one that inflates past it is not");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #347, the TIFF half: a strip that says it is 4 MiB, against a limit of
/// 1.5 MiB, is refused as over the limit; one within it is the control.
#[test]
fn a_tiff_strip_longer_than_the_limit_is_refused() {
    let dir = scratch("strip");
    let open = |name: &str, claim: u32| {
        let path = dir.join(name);
        std::fs::write(&path, tiff_with_strip_claim(claim)).unwrap();
        image::DynamicImage::from_decoder(Viewport::open_decoder(&path, 1 << 20).expect("opens"))
    };
    assert!(open("honest.tif", 1).is_ok(), "a strip within the limit decodes");
    let e = open("greedy.tif", 4 << 20).err().expect("a strip past the limit is refused");
    assert!(matches!(e, image::ImageError::Limits(_)), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #337: an image wider than the GPU's texture limit must not take the whole
/// viewport down. A non-raw is shrunk to the limit, keeping what the file says
/// about its own size; one that still gets to the viewport too big is refused
/// before a texture is made; and a photo opened next shows.
#[test]
fn a_non_raw_wider_than_the_gpu_opens_without_losing_the_viewport() {
    let Some(mut vp) = test_viewport(64, 64) else {
        eprintln!("skipping: no GPU window");
        return;
    };
    let limit = vp.max_texture_side();
    let dir = scratch("wide");
    let path = dir.join("wide.png");
    // One pixel past the limit, and one pixel high: a few KB on disk.
    image::RgbImage::from_fn(limit + 1, 1, |x, _| image::Rgb([if x < limit / 2 { 250 } else { 5 }, 40, 40]))
        .save(&path)
        .unwrap();
    let d = Viewport::decode_rgb_image(&path, 1, limit, &CancelFlag::default()).expect("decode");
    assert_eq!((d.w, d.h, d.full_w, d.full_h), (limit, 1, limit + 1, 1), "shrunk to the limit, still one pixel high");
    let loaded = vp.load_decoded_image(&d);
    assert!(vp.lost().is_none(), "the viewport survives a too-wide image: {:?}", vp.lost());
    let stats = loaded.expect("opens");
    assert_eq!((stats.width, stats.full_width), (limit, limit + 1), "the file's own width is reported");
    let shown = working_image(&vp);
    assert!(shown[0][0] > 0.9 && shown[limit as usize - 1][0] < 0.01, "and it is the picture, shrunk");

    let too_wide = DecodedImage { samples: Samples::Rgba8(Vec::new()), w: limit + 1, h: 1, full_w: limit + 1, full_h: 1, orientation: 1, decode_ms: 0.0 };
    let e = vp.load_decoded_image(&too_wide).err().expect("refused");
    assert!(e.to_string().contains(&format!("{}x1 is too wide for this GPU (limit {limit})", limit + 1)), "{e}");
    assert!(vp.lost().is_none(), "refused, not lost: {:?}", vp.lost());

    // Pixels that are not the size the image says are an error too, not a panic.
    let short = DecodedImage { samples: Samples::Rgba8(vec![0; 10]), w: 16, h: 8, full_w: 16, full_h: 8, orientation: 1, decode_ms: 0.0 };
    let e = vp.load_decoded_image(&short).err().expect("refused");
    assert!(e.to_string().contains("a 16x8 image takes 512 bytes of pixels, not 10"), "{e}");

    let small = dir.join("small.png");
    image::RgbImage::new(16, 8).save(&small).unwrap();
    let d = Viewport::decode_rgb_image(&small, 1, limit, &CancelFlag::default()).expect("decode");
    vp.load_decoded_image(&d).expect("a photo opened next shows");
    vp.render().expect("render");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #337, the raw half: a Bayer plane cannot be shrunk, so a sensor wider than
/// the limit is refused, with a reason the user can read, and the viewport
/// stays whole. A refused open also leaves the photo already open as it was:
/// its zoomed-in window demosaics with the shared look table.
#[test]
fn a_raw_wider_than_the_gpu_is_refused_and_the_viewport_stays_whole() {
    let Some(mut vp) = test_viewport(64, 64) else {
        eprintln!("skipping: no GPU window");
        return;
    };
    let limit = vp.max_texture_side();
    // Only the width is read before the refusal, so the plane can stay small.
    let mut wide = synthetic_raw(64);
    wide.full_w = limit + 2;
    let loaded = vp.load_decoded(&wide);
    assert!(vp.lost().is_none(), "the viewport survives a too-wide sensor: {:?}", vp.lost());
    let e = loaded.err().expect("refused");
    assert!(e.to_string().contains("too wide for this GPU"), "{e}");

    // A plane the GPU rejects at the upload, not by its size, is an error too.
    let mut short = synthetic_raw(64);
    short.bayer.truncate(10);
    let loaded = vp.load_decoded(&short);
    assert!(vp.lost().is_none(), "the viewport survives a refused upload: {:?}", vp.lost());
    assert!(loaded.is_err(), "refused");
    vp.load_decoded(&synthetic_raw(64)).expect("a photo opened next shows");

    // A photo with a 100-float look table is open; a refused one with a bigger
    // table (a different camera's profile) must not have written its own.
    let mut open = synthetic_raw(64);
    open.look_data = vec![0.0; 100];
    vp.load_decoded(&open).expect("load");
    assert_eq!(vp.demosaic.look_len, 100);
    let mut refused = synthetic_raw(32);
    refused.look_data = vec![0.0; 500];
    refused.bayer.truncate(10);
    assert!(vp.load_decoded(&refused).is_err(), "refused");
    assert_eq!(vp.demosaic.look_len, 100, "the refused photo's look table was not uploaded");
    let kept = vp.image.as_ref().expect("the open photo is still open");
    assert_eq!((kept.width, kept.height), (32, 32), "and it is the one that was open");
}

/// What a 24 MP and a 45 MP JPEG cost to open: the decode (a blocking-pool
/// thread in the app) and the upload + convert + mip chain, which is what the
/// render thread is busy for (the 16-bit lines: the same pixels as 16-bit
/// samples). A number to read, not a check.
/// `cargo test -p storylight-pipeline --lib non_raw_open_timing -- --ignored --nocapture`
#[test]
#[ignore]
fn non_raw_open_timing() {
    let Some(mut vp) = test_viewport(64, 64) else {
        eprintln!("skipping: no GPU window");
        return;
    };
    let dir = scratch("timing");
    // What an empty submit and wait costs: a floor under every figure below
    // that includes a wait for the GPU.
    let t = Instant::now();
    vp.queue.submit([]);
    vp.device.poll(wgpu::PollType::Wait).expect("poll");
    println!("an empty submit + wait: {:.1} ms", t.elapsed().as_secs_f32() * 1000.0);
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
        let d8 = Viewport::decode_rgb_image(&path, 1, ROOMY, &CancelFlag::default()).expect("decode");
        let decode_wall = t.elapsed().as_secs_f32() * 1000.0;
        let Samples::Rgba8(px) = &d8.samples else { unreachable!("a JPEG is 8-bit") };
        let samples = Samples::Rgba16(px.iter().map(|&v| v as u16 * 257).collect());
        let d16 = DecodedImage { samples, w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 };
        for (depth, d) in [(8, &d8), (16, &d16)] {
            let t = Instant::now();
            let stats = vp.load_decoded_image(d).expect("load");
            let load_wall = t.elapsed().as_secs_f32() * 1000.0;
            println!(
                "{w}x{h} ({:.0} MP) {depth}-bit: decode {decode_wall:.0} ms | render thread {load_wall:.0} ms = upload+convert {:.0} + mips {:.0} + rest {:.0}",
                (w as f32 * h as f32) / 1e6,
                stats.upload_ms,
                stats.mipgen_ms,
                load_wall - stats.upload_ms - stats.mipgen_ms,
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Lightroom HDR DNG's samples (#545): camera light through the matrix and times the gain, nothing below zero, and
/// shrunk by whole factors with the light averaged. The arithmetic only, no GPU.
#[test]
fn linear_light_is_taken_to_the_working_primaries_and_shrunk_by_averaging() {
    let f = |b: u16| half::f16::from_bits(b).to_f32();
    // A matrix whose rows sum to 1 keeps grey grey: equal channels stay equal, times the gain.
    let m = [[1.66, -0.587_641, -0.072_359], [-0.124_55, 1.1329, -0.008_35], [-0.018_151, -0.100_579, 1.118_73]];
    let (bits, w, h) = linear_f16(&[0.5, 0.5, 0.5, 0.25, 0.25, 0.25], 2, 1, &m, 2.0, 100);
    assert_eq!((w, h), (2, 1));
    for (px, want) in [(&bits[0..4], 1.0), (&bits[4..8], 0.5)] {
        for c in 0..3 {
            assert!((f(px[c]) - want).abs() < 2e-3, "channel {c}: {} for {want}", f(px[c]));
        }
        assert_eq!(f(px[3]), 1.0, "alpha");
    }
    // A pure green this matrix takes outside sRGB has red and blue below zero, and they are cut.
    let (bits, ..) = linear_f16(&[0.0, 1.0, 0.0], 1, 1, &m, 1.0, 100);
    assert_eq!(f(bits[0]), 0.0);
    assert_eq!(f(bits[2]), 0.0);
    assert!((f(bits[1]) - 1.132_9).abs() < 2e-3, "green {}", f(bits[1]));
    // Wider than the limit by a factor of 2: each output pixel is the mean of a 2 x 2 block, and an odd edge keeps its
    // own (smaller) block.
    let grey: Vec<f32> = (0..3 * 3).flat_map(|i| [i as f32; 3]).collect();
    let (bits, w, h) = linear_f16(&grey, 3, 3, &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], 1.0, 2);
    assert_eq!((w, h), (2, 2));
    assert!((f(bits[0]) - 2.0).abs() < 1e-2, "mean of 0,1,3,4 is {}", f(bits[0]));
    assert!((f(bits[4]) - 3.5).abs() < 1e-2, "the edge column of 2 and 5 is its own block: {}", f(bits[4]));
    assert!((f(bits[8]) - 6.5).abs() < 1e-2, "the edge row of 6 and 7: {}", f(bits[8]));
    assert!((f(bits[12]) - 8.0).abs() < 1e-2, "the corner is the one pixel {}", f(bits[12]));
}

/// The GPU convert takes half-float bits as they are: what `linear_f16` writes is in the working image unchanged, light
/// above 1 included, across more than one upload band.
#[test]
fn linear_light_reaches_the_working_image_unchanged() {
    let Some(mut vp) = test_viewport(64, 64) else {
        eprintln!("skipping: no GPU window");
        return;
    };
    let (w, h) = (1500u32, 1100u32);
    let bits: Vec<u16> = (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let v = |n: u32| half::f16::from_f32((n % 4000) as f32 / 100.0).to_bits();
            [v(x), v(y), v(x + y), half::f16::ONE.to_bits()]
        })
        .collect();
    let d = DecodedImage { samples: Samples::LinearF16(bits.clone()), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 };
    vp.load_decoded_image(&d).expect("load");
    let got = working_image(&vp);
    assert_eq!(got.len(), bits.len() / 4);
    for (i, g) in got.iter().enumerate() {
        for k in 0..4 {
            assert_eq!(half::f16::from_f32(g[k]).to_bits(), bits[i * 4 + k], "pixel {i} channel {k}");
        }
    }
}

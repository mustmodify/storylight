//! #1158: the uploads that no longer go through an 8-bit texture give what the old ones gave, and the load check counts what is wrong.

use super::*;
use crate::load_check;

/// Made-up pixels in which every channel and both halves of a 16-bit code differ from pixel to pixel.
fn noise16(n: usize) -> Vec<u16> {
    (0..n as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 9) as u16).collect()
}

fn image(samples: Samples, w: u32, h: u32) -> DecodedImage {
    DecodedImage { samples, w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 }
}

/// 8 bits, 16 bits and half floats, at widths that are not multiples of 16 (one pixel too), the widest over more than one
/// upload band: the working image through the storage buffer is what the processor makes of the pixels, and what the old
/// texture upload made of them.
#[test]
fn the_buffer_upload_is_the_texture_upload_at_every_depth_width_and_band() {
    let Some(vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    drop(vp);
    for (w, h8, h16) in [(1u32, 33u32, 33u32), (17, 40, 40), (1019, 2100, 1100)] {
        let cases = [
            ("8-bit", image(Samples::Rgba8(noise16((w * h8 * 4) as usize).iter().map(|&v| (v >> 8) as u8).collect()), w, h8)),
            ("16-bit", image(Samples::Rgba16(noise16((w * h16 * 4) as usize)), w, h16)),
            // half floats of light from 0 to 2
            ("half float", image(Samples::LinearF16(noise16((w * h16 * 4) as usize).iter().map(|&v| half::f16::from_f32(v as f32 / 32768.0).to_bits()).collect()), w, h16)),
        ];
        for (depth, d) in cases {
            let ways = load_check::run(&d, 1).expect("check");
            for way in &ways {
                assert_eq!(way.bad_loads(), Vec::<usize>::new(), "{depth} {w}x{}: {:?}", d.h, way.details());
            }
        }
    }
}

/// The same pixels put up both ways, drawn by the display shader: the same bytes on the screen.
#[test]
fn the_first_picture_draws_the_same_bytes_as_an_8_bit_texture_did() {
    // the picture's own size, so a texel is a pixel; and a window it has to be scaled into
    for (w, h, win, allowed) in [(1019u32, 2100u32, (1019u32, 2100u32), 0i32), (17, 9, (17, 9), 0), (301, 199, (128, 128), 1)] {
        let Ok(mut vp) = Viewport::new_offscreen(win.0, win.1, TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        let rgba: Vec<u8> = noise16((w * h * 4) as usize).iter().enumerate().map(|(i, &v)| if i % 4 == 3 { 255 } else { (v >> 8) as u8 }).collect();
        vp.load_preview(&rgba, w, h).expect("shown");
        assert!(vp.showing_preview());
        vp.render().expect("render");
        let now = vp.read_offscreen().expect("read");
        let old = load_check::preview_through_texture(&vp, &rgba, w, h, wgpu::TextureUsages::empty()).expect("old");
        let view = old.create_view(&Default::default());
        vp.preview_bind_group = Some(vp.display_bind(&view, &view, &vp.no_detail, &vp.no_base));
        vp.render().expect("render");
        let was = vp.read_offscreen().expect("read");
        assert!(now.iter().any(|&v| v > 100), "something is drawn");
        let worst = now.iter().zip(&was).map(|(&a, &b)| (a as i32 - b as i32).abs()).max().unwrap_or(0);
        assert!(worst <= allowed, "{w}x{h} in {win:?}: {worst} codes from the old texture");
    }
}

/// The noise (#1161) is the two sizes, each copied without storage usage and with it, and it differs from load to load: a
/// texture left holding the last load's pixels would be counted.
#[test]
fn the_check_copies_noise_without_and_with_storage_usage() {
    for ((w, h), pair) in load_check::NOISE.iter().zip(load_check::WAYS[4..].chunks(2)) {
        assert_eq!(pair, [format!("noise {w}x{h}, copied without storage usage"), format!("noise {w}x{h}, copied with storage usage")]);
        let (a, b) = (load_check::noise(*w, *h, 0), load_check::noise(*w, *h, 1));
        assert_eq!(a.len(), (w * h * 4) as usize);
        assert!(a.iter().zip(&b).filter(|(x, y)| x != y).count() > a.len() / 2);
    }
}

/// The first picture's texture goes when the full picture arrives: its bind group, its one holder, is dropped.
#[test]
fn the_full_picture_drops_the_first_pictures_texture() {
    let Some(mut vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    vp.load_preview(&[128; 16 * 8 * 4], 16, 8).expect("shown");
    assert!(vp.preview_bind_group.is_some());
    vp.load_decoded_image(&image(Samples::Rgba8(vec![128; 16 * 8 * 4]), 16, 8)).expect("load");
    assert!(vp.preview_bind_group.is_none() && !vp.showing_preview());
}

/// A picture the GPU will not take comes back as the reason, for the app's log, and leaves the viewport usable.
#[test]
fn a_refused_first_picture_is_answered_with_why_and_the_viewport_lives() {
    let Some(mut vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    let too_wide = vp.max_texture_side() + 1;
    let why = vp.load_preview(&vec![0; too_wide as usize * 4], too_wide, 1).expect_err("refused");
    assert!(!why.is_empty());
    assert!(!vp.showing_preview() && vp.lost().is_none(), "{:?}", vp.lost());
    vp.render().expect("render");
}

/// The upload shaders read the picture from a buffer. An integer or 8-bit source texture is what speckled.
#[test]
fn no_upload_shader_reads_the_picture_from_a_texture() {
    for (name, text) in [("convert", include_str!("../shaders/convert.wgsl")), ("preview", include_str!("../shaders/preview.wgsl"))] {
        assert!(text.contains("var<storage, read> src: array<u32>"), "{name}");
        assert!(!text.contains("texture_2d<"), "{name} samples a texture");
    }
}

/// A block that is wrong is counted where it is, and only it.
#[test]
fn the_check_counts_a_planted_block_where_it_is() {
    let load = load_check::tally_for_test(&[(64, 40, 200.0), (65, 40, 200.0), (71, 43, 9.0), (3, 0, 1.9), (200, 1024, f32::NAN)]);
    assert_eq!(load.bad_pixels, 4, "1.9 codes is within the tolerance; a NaN is not");
    assert_eq!(load.bad_blocks, 2);
    assert_eq!(load.positions, [(64, 40), (200, 1024)]);
    let way = load_check::Way { name: "x", loads: vec![Default::default(), load] };
    assert_eq!(way.bad_loads(), [2]);
    assert!(way.details()[0].contains("load 2: 4 bad pixels in 2 blocks, at 64,40 200,1024"), "{:?}", way.details());
}

/// The first picture and the working image, put up the old way and the new: what the calling (render) thread spends, what it is
/// until the GPU has it, and the first picture's texture. Numbers to read, not a check.
/// `cargo test -p storylight-pipeline --lib upload_timing -- --ignored --nocapture`
#[test]
#[ignore]
fn upload_timing() {
    let Some(vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    let wait = || vp.device.poll(wgpu::PollType::Wait).expect("poll");
    let converter = crate::compute_pipeline(&vp.device, "check-convert", include_str!("../shaders/convert_texture.wgsl"), "convert");
    for (w, h) in [(6000u32, 4000u32), (8192, 5464)] {
        let rgba: Vec<u8> = noise16((w * h * 4) as usize).iter().map(|&v| (v >> 8) as u8).collect();
        let d = image(Samples::Rgba8(rgba.clone()), w, h);
        // the median of five, in ms: (on the calling thread, until the GPU is done)
        let time = |f: &mut dyn FnMut()| {
            let mut runs: Vec<(f32, f32)> = (0..5)
                .map(|_| {
                    wait();
                    let t = Instant::now();
                    f();
                    let cpu = t.elapsed().as_secs_f32() * 1000.0;
                    wait();
                    (cpu, t.elapsed().as_secs_f32() * 1000.0)
                })
                .collect();
            runs.sort_by(|a, b| a.1.total_cmp(&b.1));
            runs[2]
        };
        let mp = (w * h) as f32 / 1e6;
        let old = time(&mut || drop(load_check::preview_through_texture(&vp, &rgba, w, h, wgpu::TextureUsages::empty()).expect("old")));
        let new = time(&mut || drop(vp.upload_preview(&rgba, w, h).expect("new")));
        let mib = |bytes: u32| (w * h) as f64 * bytes as f64 / (1 << 20) as f64;
        println!("first picture {mp:.0} MP: old {:.0} ms on the thread, {:.0} ms done, texture {:.0} MiB | new {:.0} ms, {:.0} ms, {:.0} MiB", old.0, old.1, mib(4), new.0, new.1, mib(8));
        let texture = allocate_texture(&vp.device, "timing-working", w, h, 1, wgpu::TextureFormat::Rgba16Float, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING).expect("working");
        let old = time(&mut || load_check::convert_through_texture(&vp, &converter, &texture, &d).expect("old"));
        let new = time(&mut || vp.convert_into(&texture, &d).expect("new"));
        println!("working image {mp:.0} MP: old {:.0} ms on the thread, {:.0} ms done | new {:.0} ms, {:.0} ms", old.0, old.1, new.0, new.1);
    }
}

/// #1170: a slider's frame at full, half and quarter size, until the card has drawn it. Numbers to read, not a check.
#[test]
#[ignore]
fn drag_size_timing() {
    let (iw, ih) = (6000u32, 4000u32);
    let rgba: Vec<u8> = noise16((iw * ih * 4) as usize).iter().map(|&v| (v >> 8) as u8).collect();
    let d = image(Samples::Rgba8(rgba), iw, ih);
    let Some(mut vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    println!("adapter: {}", vp.adapter_info);
    vp.load_decoded_image(&d).expect("load");
    vp.resize(3200, 2000);
    for scale in [1.0f32, 0.5, 0.25] {
        vp.set_draft(scale);
        for (name, detail, noise) in [("exposure", false, false), ("all detail sliders", true, false), ("noise reduction moving", true, true)] {
            if detail {
                (vp.params.texture, vp.params.clarity, vp.params.dehaze, vp.params.sharpen_amount) = (0.5, 0.5, 0.3, 0.8);
                (vp.params.highlights, vp.params.shadows) = (-0.5, 0.5);
            }
            let mut ms: Vec<f32> = (0..9)
                .map(|i| {
                    vp.device.poll(wgpu::PollType::Wait).expect("poll");
                    vp.params.exposure_ev = 0.01 * i as f32;
                    vp.params.noise_luminance = if noise { 0.3 + 0.01 * i as f32 } else { 0.0 };
                    let t = Instant::now();
                    vp.render().expect("render");
                    vp.device.poll(wgpu::PollType::Wait).expect("poll");
                    t.elapsed().as_secs_f32() * 1000.0
                })
                .collect();
            ms.sort_by(f32::total_cmp);
            println!("{scale} of 3200x2000 {name}: median {:.1} ms, worst {:.1} ms", ms[4], ms[8]);
        }
        (vp.params.texture, vp.params.clarity, vp.params.dehaze, vp.params.sharpen_amount) = (0.0, 0.0, 0.0, 0.0);
        (vp.params.highlights, vp.params.shadows) = (0.0, 0.0);
    }
}

/// #1170: a smaller drag frame is the same picture scaled up over the whole window, and a picture shown at or past its own pixels is
/// drawn full size whatever was asked.
#[test]
fn a_smaller_frame_is_the_same_picture_and_never_a_zoomed_one() {
    let Ok(mut vp) = Viewport::new_offscreen(200, 200, wgpu::TextureFormat::Rgba8Unorm) else {
        crate::tests::no_gpu("GPU adapter");
        return;
    };
    let rgba: Vec<u8> = (0..800u32 * 800).flat_map(|i| [(i % 800 * 255 / 800) as u8, (i / 800 * 255 / 800) as u8, 90, 255]).collect();
    vp.load_decoded_image(&image(Samples::Rgba8(rgba), 800, 800)).expect("load");
    vp.render().expect("render");
    assert!(!vp.drew_small());
    let full = vp.read_offscreen().expect("read");
    vp.set_draft(0.5);
    vp.render().expect("render");
    assert!(vp.drew_small());
    let small = vp.read_offscreen().expect("read");
    assert!(vp.lost().is_none(), "{:?}", vp.lost());
    let apart: u64 = full.iter().zip(&small).map(|(a, b)| a.abs_diff(*b) as u64).sum();
    assert_eq!(small.len(), full.len());
    assert!(apart / (full.len() as u64) < 3, "the same picture, {} levels apart on average", apart / full.len() as u64);
    vp.panes = vec![Pane { window: [0.0, 0.0, 0.2, 0.2], ..Pane::FULL }];
    vp.render().expect("render");
    assert!(!vp.drew_small(), "160 pixels of the photo over 200: past its own pixels");
}

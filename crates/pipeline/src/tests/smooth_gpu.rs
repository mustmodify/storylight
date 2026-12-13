//! Smooth (#907) on the GPU: the field smooth.wgsl builds is the one smooth.rs builds (the CPU twin), and the picture it flattens keeps what it
//! should. A GPU test: it skips without an adapter, and fails with STORYLIGHT_REQUIRE_GPU set.

use super::*;

const SIDE: u32 = 256;

/// The sRGB byte of a linear value.
fn to_byte(lin: f32) -> u8 {
    let s = if lin <= 0.0031308 { lin * 12.92 } else { 1.055 * lin.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}
fn to_linear(byte: u8) -> f32 {
    let g = byte as f32 / 255.0;
    if g <= 0.04045 { g / 12.92 } else { ((g + 0.055) / 1.055).powf(2.4) }
}

/// A studio floor in the lower part of a square picture: a light falloff, creases and fine grain (as a linear EV offset), the bytes of it.
fn floor(x: u32, y: u32) -> u8 {
    let s = SIDE as f32 / 1440.0;
    let (fx, fy) = (x as f32 / s, y as f32 / s);
    let falloff = -0.6 * (x as f32 / SIDE as f32);
    let crease = 0.14 * ((fx / 40.0).sin() + (fy / 70.0 + fx / 130.0).sin() * 0.7);
    let grain = 0.04 * (((x * 7 + y * 13) % 5) as f32 / 2.0 - 1.0);
    to_byte(0.4 * (falloff + crease + grain).exp2())
}

/// A mask that is 1 over the lower part of the picture and eases off to 0 at 60% down, with Smooth at `strength`.
fn floor_mask(strength: f32) -> masks::Mask {
    masks::Mask {
        invert: false,
        amount: 1.0,
        components: vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Linear { x0: 0.5, y0: 0.9, x1: 0.5, y1: 0.55 } }],
        points: Vec::new(),
        local: masks::Local { smooth: strength, ..Default::default() },
    }
}

fn viewport(grey: impl Fn(u32, u32) -> u8, masks: Vec<masks::Mask>) -> Option<Viewport> {
    let mut vp = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm).ok()?;
    let mut px = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let g = grey(x, y);
            px.extend_from_slice(&[g, g, g, 255]);
        }
    }
    let d = DecodedImage { samples: Samples::Rgba8(px), w: SIDE, h: SIDE, full_w: SIDE, full_h: SIDE, orientation: 1, decode_ms: 0.0 };
    vp.load_decoded_image(&d).expect("load");
    vp.masks = masks;
    Some(vp)
}

/// The plane's texels, rgba, read back.
fn read_plane(vp: &Viewport) -> Vec<[f32; 4]> {
    let row = SIDE * 8;
    let buf = vp.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test-smooth-readback"),
        size: (row * SIDE) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = vp.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        vp.smooth_tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(SIDE) } },
        wgpu::Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: 1 },
    );
    vp.queue.submit([enc.finish()]);
    let slice = buf.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    vp.device.poll(wgpu::PollType::Wait).expect("poll");
    let data = slice.get_mapped_range();
    let halves: &[half::f16] = bytemuck::cast_slice(&data);
    halves.chunks(4).map(|c| [c[0].to_f32(), c[1].to_f32(), c[2].to_f32(), c[3].to_f32()]).collect()
}

/// The CPU twin's field of the same picture and mask: the grid is the picture (a square one: one texel is one pixel).
fn twin(m: &masks::Mask, strength: f32) -> crate::smooth::Field {
    let n = (SIDE * SIDE) as usize;
    let (mut lum, mut weight) = (vec![0.0f32; n], vec![0.0f32; n]);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let i = (y * SIDE + x) as usize;
            lum[i] = to_linear(floor(x, y));
            let pos = [(x as f32 + 0.5) / SIDE as f32, (y as f32 + 0.5) / SIDE as f32];
            weight[i] = (m.alpha(masks::Pixel::default().at(pos, 1.0)) * strength).clamp(0.0, 1.0);
        }
    }
    crate::smooth::field(&lum, &weight, SIDE as usize, SIDE as usize, 1.0)
}

#[test]
fn the_gpu_field_is_the_cpu_twins() {
    let m = floor_mask(1.0);
    let Some(mut vp) = viewport(floor, vec![m.clone()]) else {
        super::no_gpu("GPU adapter");
        return;
    };
    vp.export_rgb8(SIDE, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
    let plane = read_plane(&vp);
    let cpu = twin(&m, 1.0);
    let (mut worst_large, mut worst_m, mut counted, mut covered) = (0.0f32, 0.0f32, 0, 0);
    for (i, t) in plane.iter().enumerate() {
        worst_m = worst_m.max((t[1] - cpu.weight[i]).abs());
        if cpu.weight[i] > 0.05 {
            counted += 1;
            worst_large = worst_large.max((t[0] - cpu.large[i]).abs());
        }
        if t[1] > 0.5 {
            covered += 1;
        }
    }
    for y in (0..SIDE).step_by(32) {
        let i = (y * SIDE + 128) as usize;
        eprintln!("  row {y}: GPU large {:.3} M {:.3} | CPU large {:.3} M {:.3}", plane[i][0], plane[i][1], cpu.large[i], cpu.weight[i]);
    }
    eprintln!("Smooth field, GPU against the CPU twin: broad level off by at most {worst_large:.4} EV over {counted} texels, weight by at most {worst_m:.4}");
    assert!(covered > 5000, "the field has the mask in it: {covered} texels");
    assert!(worst_large < 0.03, "the broad level is the twin's: {worst_large} EV");
    assert!(worst_m < 0.02, "the weight is the twin's: {worst_m}");
}

#[test]
fn smooth_flattens_creases_and_leaves_the_rest_alone() {
    let (Some(mut off), Some(mut on), Some(mut half)) =
        (viewport(floor, vec![floor_mask(0.0)]), viewport(floor, vec![floor_mask(1.0)]), viewport(floor, vec![floor_mask(0.5)]))
    else {
        super::no_gpu("GPU adapter");
        return;
    };
    let shot = |vp: &mut Viewport| vp.export_rgb8(SIDE, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
    let (a, b, c) = (shot(&mut off), shot(&mut on), shot(&mut half));
    let at = |img: &ExportImage, x: u32, y: u32| img.rgb[((y * SIDE + x) * 3) as usize] as f32;
    // the creases are what the lower part of the picture varies by at 5 to 300 px: its spread in bytes over a window of the lit floor
    let spread = |img: &ExportImage| -> f32 {
        let mut vals = vec![];
        for y in 200..250 {
            for x in 30..110 {
                vals.push(at(img, x, y));
            }
        }
        let mean = vals.iter().sum::<f32>() / vals.len() as f32;
        (vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / vals.len() as f32).sqrt()
    };
    let (s_off, s_half, s_on) = (spread(&a), spread(&c), spread(&b));
    eprintln!("Smooth on the GPU: the floor's spread {s_off:.2} -> {s_half:.2} (half) -> {s_on:.2} (full)");
    assert!(s_on < s_off * 0.8, "creases flatten: {s_off} -> {s_on}");
    assert!(s_half < s_off && s_half > s_on, "half is between: {s_off} {s_half} {s_on}");
    // outside the mask (the top third) nothing moves
    let mut worst = 0.0f32;
    for y in 0..70 {
        for x in 0..SIDE {
            worst = worst.max((at(&a, x, y) - at(&b, x, y)).abs());
        }
    }
    assert!(worst <= 1.0, "outside the mask is as it was: {worst} levels");
    // the falloff stays: the left-to-right fall of the floor's mean is kept to a few levels
    let mean = |img: &ExportImage, x0: u32, x1: u32| -> f32 { (200..250).map(|y| (x0..x1).map(|x| at(img, x, y)).sum::<f32>()).sum::<f32>() / (50.0 * (x1 - x0) as f32) };
    let (fall_off, fall_on) = (mean(&a, 8, 40) - mean(&a, 215, 247), mean(&b, 8, 40) - mean(&b, 215, 247));
    assert!((fall_on - fall_off).abs() < 6.0 && fall_on > 10.0, "the falloff stays: {fall_off} -> {fall_on}");
}

/// #1079: Smooth's field is built from the picture after white balance (smooth.wgsl), so a Temp or Tint move must build it again; it used to keep the
/// field made at the old white balance until a mask or the exposure changed.
#[test]
fn the_smooth_field_is_built_again_when_temp_or_tint_move() {
    let Some(mut vp) = viewport(floor, vec![floor_mask(1.0)]) else {
        super::no_gpu("GPU adapter");
        return;
    };
    let mut keys = vec![];
    for (temp, tint) in [(0.0, 0.0), (0.6, 0.0), (0.6, -0.5)] {
        vp.params.temp = temp;
        vp.params.tint = tint;
        vp.export_rgb8(SIDE, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
        keys.push(vp.smooth_key.expect("the field was built"));
    }
    assert_ne!(keys[0], keys[1], "Temp changes the field's key");
    assert_ne!(keys[1], keys[2], "Tint changes the field's key");
}

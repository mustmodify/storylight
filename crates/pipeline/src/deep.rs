//! The deep-denoised frame (#933 (d), S2a and S2b) as the viewport receives it.
//!
//! The viewport never reads a file. The app prepares, on a worker thread (disk read, hash check, f16 to texels), the texels of the 100% window
//! and of the half-size working image, and hands them over through a [`DeepSource`]. What the render thread does with them is bounded:
//! [`BandUpload`] writes them into a SECOND texture [`BAND_ROWS`] rows a frame, so no frame gets a whole window's copy and nothing half
//! written is ever on screen; the last band's frame swaps the new texture in.

use std::sync::Arc;

/// The most rows one frame uploads: about 10 MB at 5000 photosites wide (a memcpy of a couple of milliseconds).
pub const BAND_ROWS: u32 = 256;

/// Where the denoised texels come from. Both calls answer at once and never read a disk: `None` is "not ready, ask again next frame".
pub trait DeepSource: Send + Sync {
    /// The window `rect` (`[x, y, w, h]` photosites of the 2w x 2h frame) as normalised CAMERA RGB (what the model returns: black-subtracted,
    /// white = 1, no white balance, no profile; signed) in half-float bits, RGBA row by row, `w * h * 4` values, alpha ignored. The viewport
    /// develops each band with the photo's current profile as it uploads it (`develop_cs`), so a profile change needs no new source.
    fn window(&self, rect: [u32; 4]) -> Option<Arc<Vec<u16>>>;
    /// The working image, camera RGB as above: `(width, height, texels)`, `width * height * 4` values (the 2 x 2 mean of the full-size frame).
    fn base(&self) -> Option<(u32, u32, Arc<Vec<u16>>)>;
}

/// The row ranges `(first, count)` an upload of `h` rows is made in, `rows` at most each: they cover `0..h` once, in order.
pub fn band_ranges(h: u32, rows: u32) -> Vec<(u32, u32)> {
    let rows = rows.max(1);
    (0..h).step_by(rows as usize).map(|y| (y, rows.min(h - y))).collect()
}

/// An upload into a new texture, a band a frame.
pub struct BandUpload {
    pub texture: wgpu::Texture,
    data: Arc<Vec<u16>>,
    w: u32,
    h: u32,
    next: u32,
}

impl BandUpload {
    /// `texture` is `w` x `h` (mip 0 is written), `data` its `w * h * 4` texels; `None` when they do not fit.
    pub fn new(texture: wgpu::Texture, data: Arc<Vec<u16>>, w: u32, h: u32) -> Option<Self> {
        (w > 0 && h > 0 && data.len() == w as usize * h as usize * 4 && texture.width() == w && texture.height() == h)
            .then_some(BandUpload { texture, data, w, h, next: 0 })
    }

    /// Write the next band. True when the last band has been written.
    pub fn step(&mut self, queue: &wgpu::Queue) -> bool {
        if self.next >= self.h {
            return true;
        }
        let rows = BAND_ROWS.min(self.h - self.next);
        let row_texels = self.w as usize * 4;
        let from = self.next as usize * row_texels;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: self.next, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&self.data[from..from + rows as usize * row_texels]),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.w * 8), rows_per_image: Some(rows) },
            wgpu::Extent3d { width: self.w, height: rows, depth_or_array_layers: 1 },
        );
        self.next += rows;
        self.next >= self.h
    }

    /// Hand the next band to `write(first row, rows, texels)` (`rows * w * 4` values) instead of copying it into `texture` here: the caller
    /// develops it into `texture` (#933 X). True when the last band has been handed over.
    pub fn step_with(&mut self, write: impl FnOnce(u32, u32, &[u16])) -> bool {
        if self.next >= self.h {
            return true;
        }
        let rows = BAND_ROWS.min(self.h - self.next);
        let row_texels = self.w as usize * 4;
        let from = self.next as usize * row_texels;
        write(self.next, rows, &self.data[from..from + rows as usize * row_texels]);
        self.next += rows;
        self.next >= self.h
    }

    pub fn width(&self) -> u32 {
        self.w
    }

    pub fn is_done(&self) -> bool {
        self.next >= self.h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bands_cover_every_row_once_in_order_and_none_is_over_the_limit() {
        for h in [1u32, 2, 255, 256, 257, 511, 512, 513, 4096, 8192] {
            let b = band_ranges(h, BAND_ROWS);
            let mut at = 0;
            for (y, n) in &b {
                assert_eq!(*y, at, "h {h}: a band starts where the last ended");
                assert!(*n >= 1 && *n <= BAND_ROWS);
                at += n;
            }
            assert_eq!(at, h, "h {h}: every row");
            assert_eq!(b.len() as u32, h.div_ceil(BAND_ROWS));
        }
        assert!(band_ranges(0, 256).is_empty());
        assert_eq!(band_ranges(5, 0), vec![(0, 1), (1, 1), (2, 1), (3, 1), (4, 1)], "a zero limit is one row, not a hang");
    }

    /// What one band costs the render thread at the biggest window (24 MP, 192 MB) and at the 45 MP working image's size (5464 x 8192 frame: the
    /// half-size image is 2732 x 4096): the time of `step` (the copy into wgpu's staging) and of the `submit` that sends it, per band. A
    /// measurement, not a check: run with `--ignored --nocapture`.
    #[test]
    #[ignore = "GPU measurement"]
    fn what_a_band_costs_the_render_thread() {
        let Ok(vp) = crate::Viewport::new_offscreen(64, 64, wgpu::TextureFormat::Rgba8Unorm) else { return };
        for (name, w, h) in [("24 MP window", 4899u32, 4899u32), ("45 MP working image", 2732, 4096)] {
            let data = Arc::new(vec![0x3800u16; w as usize * h as usize * 4]);
            let tex = crate::allocate_window(&vp.device, w, h).expect("texture");
            let mut up = BandUpload::new(tex, data, w, h).expect("fits");
            let (mut steps, mut submits) = (Vec::new(), Vec::new());
            loop {
                let t = std::time::Instant::now();
                let done = up.step(&vp.queue);
                steps.push(t.elapsed().as_secs_f32() * 1000.0);
                let t = std::time::Instant::now();
                vp.queue.submit([]);
                submits.push(t.elapsed().as_secs_f32() * 1000.0);
                vp.device.poll(wgpu::PollType::Wait).ok(); // let the GPU finish between bands, as a frame would
                if done {
                    break;
                }
            }
            let stat = |v: &mut Vec<f32>| {
                v.sort_by(|a, b| a.partial_cmp(b).unwrap());
                (v[v.len() / 2], v[v.len() - 1])
            };
            let (s50, smax) = stat(&mut steps);
            let (u50, umax) = stat(&mut submits);
            eprintln!("{name}: {} bands of {BAND_ROWS} rows, {:.1} MB each; step p50 {s50:.2} ms max {smax:.2}; submit p50 {u50:.2} ms max {umax:.2}", submits.len(), BAND_ROWS as f32 * w as f32 * 8.0 / 1e6);
        }
    }

    /// A 24 MP window (4899 x 4899) is 20 bands, each about 10 MB: the most one frame writes.
    #[test]
    fn a_big_window_is_many_small_bands() {
        let b = band_ranges(4899, BAND_ROWS);
        assert_eq!(b.len(), 20);
        let bytes = BAND_ROWS as u64 * 4899 * 8; // a band of a 4899 wide window, 8 bytes a texel
        assert!(bytes < 11 * 1024 * 1024, "{bytes}");
    }
}

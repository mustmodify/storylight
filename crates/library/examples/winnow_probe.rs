//! What does Winnow's press-and-hold zoom cost (#579, slice 2)? Read-only, on raws you pass.
//!
//!   cargo run --release -p storylight-library --example winnow_probe -- <raw> <raw> ... (a stack)
//!
//! For the frames given (up to 8, a page): the time to decode each one's full embedded
//! preview (`preview_rgb_full`, the 45 MP JPEG on an R5) one after another, the same
//! decoded by 2, 4 and all-at-once threads, the memory one decoded preview holds and the
//! peak working set with every frame of the page held at once, the cost of cutting a 100%
//! crop out of a held preview and encoding it as JPEG, and how long a shift-only
//! registration of every frame to the first takes on 256 px luma copies (and what shift
//! it finds, in fractions of the frame).
//!
//! Numbers (2026-09-13, Windows 11, SSD, release, 8 consecutive R5 frames of the Witchy
//! stack _T1A9080-9087, 8192x5464 embedded previews):
//!   decode, one after another: 329 365 382 395 383 383 406 424 ms (mean ~385), 128 MB each;
//!   working set with all 8 held: 1052 MB (peak 1065 MB);
//!   the 8 decoded on 2 / 4 / 8 threads: 856 / 505 / 303 ms (peak 1065-1109 MB);
//!   a 700x700 crop of a held preview: 1.0 ms cut + 9.3 ms JPEG (50 KB);
//!   256 px luma copies of the 8: 469 ms; shift search +-12 px: ~40 ms a frame, shifts of
//!   0..-12 px (x) and 0..-9 px (y) of 256x171, two at the search limit, residual 31-40 on
//!   a 0-255 scale (a person moves in this burst: whole-frame shift is a poor match there).
#![cfg(windows)]

use std::time::Instant;

use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::GetCurrentProcess;

fn peak_ws_mb() -> f64 {
    let mut c = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb).expect("GetProcessMemoryInfo") };
    c.PeakWorkingSetSize as f64 / 1048576.0
}

fn ws_mb() -> f64 {
    let mut c = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb).expect("GetProcessMemoryInfo") };
    c.WorkingSetSize as f64 / 1048576.0
}

fn luma_small(rgb: &image::RgbImage, side: u32) -> (Vec<f32>, u32, u32) {
    let small = image::imageops::thumbnail(rgb, side, (side as f32 * rgb.height() as f32 / rgb.width() as f32).round().max(1.0) as u32);
    let (w, h) = (small.width(), small.height());
    let l = small.pixels().map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).collect();
    (l, w, h)
}

/// Best (dx, dy) in -r..=r that makes `b` match `a` (mean absolute difference on the overlap).
fn shift(a: &[f32], b: &[f32], w: u32, h: u32, r: i32) -> (i32, i32, f32) {
    let (w, h) = (w as i32, h as i32);
    let mut best = (0, 0, f32::MAX);
    for dy in -r..=r {
        for dx in -r..=r {
            let (mut s, mut n) = (0.0f32, 0u32);
            for y in (r.max(0))..(h - r) {
                for x in (r.max(0))..(w - r) {
                    let (bx, by) = (x + dx, y + dy);
                    if bx < 0 || by < 0 || bx >= w || by >= h {
                        continue;
                    }
                    s += (a[(y * w + x) as usize] - b[(by * w + bx) as usize]).abs();
                    n += 1;
                }
            }
            let m = s / n.max(1) as f32;
            if m < best.2 {
                best = (dx, dy, m);
            }
        }
    }
    best
}

fn main() {
    storylight_ingest::install_panic_filter();
    let paths: Vec<String> = std::env::args().skip(1).take(8).collect();
    assert!(!paths.is_empty(), "pass the frames of a stack");
    let base_ws = ws_mb();
    println!("frames: {}  working set at start {base_ws:.0} MB", paths.len());

    // One after another (the first of each is cold unless the files were read before).
    let mut full = Vec::new();
    let mut dims = Vec::new();
    for p in &paths {
        let t = Instant::now();
        let rgb = storylight_ingest::preview_rgb_full(p).expect("preview");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        println!("  decode {:<14} {:>5.0} ms  {}x{}  {:.0} MB held", p.rsplit(['\\', '/']).next().unwrap(), ms, rgb.width(), rgb.height(), (rgb.width() * rgb.height() * 3) as f64 / 1048576.0);
        dims.push((rgb.width(), rgb.height()));
        full.push(rgb);
    }
    println!("  working set with all {} previews held: {:.0} MB (peak {:.0} MB)", full.len(), ws_mb(), peak_ws_mb());

    // The 100% crop and its JPEG, from a held preview.
    let t = Instant::now();
    let (w, h) = (full[0].width(), full[0].height());
    let side = 700u32.min(w.min(h));
    let crop = image::imageops::crop_imm(&full[0], w / 2 - side / 2, h / 2 - side / 2, side, side).to_image();
    let crop_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(crop).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg).unwrap();
    println!("  crop {side}x{side} from a held preview: cut {crop_ms:.1} ms, JPEG {:.1} ms, {} KB", t.elapsed().as_secs_f64() * 1000.0, out.len() / 1024);

    // Registration on 256 px luma, shift-only, every frame to the first.
    let t = Instant::now();
    let lumas: Vec<_> = full.iter().map(|f| luma_small(f, 256)).collect();
    println!("  256 px luma copies of all frames: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    let t = Instant::now();
    for (i, (l, lw, lh)) in lumas.iter().enumerate().skip(1) {
        let (dx, dy, err) = shift(&lumas[0].0, l, *lw, *lh, 12);
        println!("  frame {} vs first: shift ({dx},{dy}) px of {lw}x{lh} = ({:+.1}%, {:+.1}%) of the frame, residual {err:.1}", i + 1, dx as f32 / *lw as f32 * 100.0, dy as f32 / *lh as f32 * 100.0);
    }
    println!("  shift search (+-12 px, {} frames): {:.0} ms", lumas.len() - 1, t.elapsed().as_secs_f64() * 1000.0);
    drop(full);

    // The same decodes in parallel.
    for threads in [2usize, 4, paths.len()] {
        if threads > paths.len() {
            continue;
        }
        let t = Instant::now();
        let chunks: Vec<Vec<String>> = (0..threads).map(|i| paths.iter().skip(i).step_by(threads).cloned().collect()).collect();
        let hs: Vec<_> = chunks
            .into_iter()
            .map(|c| std::thread::spawn(move || c.iter().map(|p| storylight_ingest::preview_rgb_full(p).expect("preview").width()).sum::<u32>()))
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        println!("  all {} frames on {threads} thread(s): {:.0} ms, peak working set {:.0} MB", paths.len(), t.elapsed().as_secs_f64() * 1000.0, peak_ws_mb());
    }
}

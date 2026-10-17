//! Standalone GPU pipeline smoke test — no Tauri app, no WebView2, just a
//! hidden native window and a real `Viewport`. Exercises `load_image` (raw
//! decode → demosaic → mip pyramid) and `render` (the full display shader,
//! including Texture/Clarity/Dehaze's local-contrast sampling) against a real
//! raw file, so shader/pipeline changes can be checked without driving the
//! app's UI.
//!
//! Usage: `cargo run -p storylight-pipeline --example render_smoke -- <path-to-raw>`

use std::num::NonZeroIsize;

use windows::core::w;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, RegisterClassW, CS_HREDRAW, CS_VREDRAW, WINDOW_EX_STYLE,
    WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

extern "system" fn wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wp: windows::Win32::Foundation::WPARAM,
    lp: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("usage: render_smoke <path-to-raw>");

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: w!("StorylightRenderSmoke"),
            ..Default::default()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("StorylightRenderSmoke"),
            w!("render_smoke"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            960,
            640,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };
    let _ = NonZeroIsize::new(hwnd.0 as isize).expect("hwnd should be non-null");

    let mut vp = storylight_pipeline::Viewport::new(hwnd.0 as isize, 960, 640)?;
    println!("adapter: {} (software: {})", vp.adapter_info, vp.is_software);

    // A shader or validation error does not panic or fail a call: the viewport records it (and a lost device) in
    // `lost()`, and the pictures just come out wrong. Look after every step (#403).
    let alive = |vp: &storylight_pipeline::Viewport, step: &str| -> anyhow::Result<()> {
        match vp.lost() {
            Some(why) => anyhow::bail!("the GPU reported an error after {step}: {why}"),
            None => Ok(()),
        }
    };
    let stats = vp.load_image(std::path::Path::new(&path))?;
    alive(&vp, "load_image")?;
    println!(
        "load_image: {}x{} decode={:.1}ms demosaic={:.1}ms mipgen={:.1}ms",
        stats.width, stats.height, stats.decode_ms, stats.demosaic_ms, stats.mipgen_ms
    );

    // Exercise every slider at once, including the new local-contrast ones,
    // across a few renders (repeated to catch anything frame-count-dependent).
    vp.params.exposure_ev = 0.3;
    vp.params.contrast = 0.2;
    vp.params.texture = 0.6;
    vp.params.clarity = -0.4;
    vp.params.dehaze = 0.7;
    vp.params.dehaze_adaptive = 0.7;
    vp.params.vibrance = 0.3;
    for i in 0..5 {
        let r = vp.render()?;
        alive(&vp, &format!("render {i}"))?;
        println!("render[{i}]: cpu_encode={:.2}ms", r.cpu_encode_ms);
    }

    // And the negative/zero edges of the new params, since those are the
    // branches most likely to divide by zero or NaN.
    vp.params.texture = -1.0;
    vp.params.clarity = 1.0;
    vp.params.dehaze = -1.0;
    vp.params.dehaze_adaptive = -1.0;
    vp.render()?;
    vp.params.dehaze_adaptive = 1.0;
    vp.render()?;
    vp.params.texture = 0.0;
    vp.params.clarity = 0.0;
    vp.params.dehaze = 0.0;
    vp.params.dehaze_adaptive = 0.0;
    vp.render()?;
    alive(&vp, "the edge-case renders")?;

    let h = loop {
        match vp.histogram() {
            Err(e) if e.to_string().contains("still compiling") => std::thread::sleep(std::time::Duration::from_millis(20)),
            other => break other?,
        }
    };
    let (rs, gs, bs, ls): (u32, u32, u32, u32) =
        (h.r.iter().sum(), h.g.iter().sum(), h.b.iter().sum(), h.luma.iter().sum());
    println!(
        "histogram: r_sum={rs} g_sum={gs} b_sum={bs} luma_sum={ls} (expect {} each)",
        stats.width * stats.height
    );
    alive(&vp, "the histogram")?;
    // Every pixel of the frame lands in one bucket of each channel, so each sums to width x height (the histogram
    // is of the picture before the crop, which the smoke test never sets).
    let want = stats.width * stats.height;
    for (name, sum) in [("r", rs), ("g", gs), ("b", bs), ("luma", ls)] {
        anyhow::ensure!(sum == want, "the {name} histogram sums to {sum}, not {want}: the shader did not count every pixel");
    }
    fn peak(buckets: &[u32; 256]) -> (usize, u32) {
        let (i, v) = buckets.iter().enumerate().max_by_key(|(_, v)| **v).unwrap();
        (i, *v)
    }
    println!("  peak buckets: r={:?} g={:?} b={:?} luma={:?}", peak(&h.r), peak(&h.g), peak(&h.b), peak(&h.luma));

    println!("OK");
    unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd); }
    Ok(())
}

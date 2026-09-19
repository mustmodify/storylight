//! Which embedded image does each rawler call hand back, for these files? (#344)
//!
//!   cargo run -p storylight-ingest --example preview_probe -- <file> [<file> ...]
//!
//! For each file: the size of `extract_thumbnail_pixels` (what `oriented_preview_rgb` uses
//! today) against `extract_preview_pixels` (what the library crate uses), or the error.
//! Read-only. The point: for a DNG the thumbnail call may hand back the IFD0 reduced
//! image (~256 px), where the preview call hands back the SubIFD preview.
//!
//! Result on JW's files (2026-09-13, rawler 0.8): thumbnail / preview
//!   _T1A9034.CR3 (R5)                      8192x5464 / 8192x5464
//!   _T1A9034-HDR.dng (Lightroom merge)      256x171  / 1024x683
//!   _T1A5937-HDR.dng, BH1A2594-HDR.dng, _GP_0793-HDR.dng,
//!   BH1A2044-Enhanced-NR.dng, BH1A3936-Enhanced-NR.dng   256x171 / 1024x683
//! so a DNG's "full preview" was the 256 px IFD0 image; the SubIFD preview is 1024 px.

fn dims(r: Result<image::DynamicImage, impl std::fmt::Debug>) -> String {
    match r {
        Ok(i) => format!("{}x{}", i.width(), i.height()),
        Err(e) => format!("error: {e:?}"),
    }
}

fn main() {
    storylight_ingest::install_panic_filter();
    println!("{:<34} {:>9}   {:<14} {:<14}", "file", "MB", "thumbnail", "preview");
    for arg in std::env::args().skip(1) {
        let p = std::path::Path::new(&arg);
        let mb = std::fs::metadata(p).map(|m| m.len() as f64 / 1048576.0).unwrap_or(0.0);
        let thumb = std::panic::catch_unwind(|| dims(rawler::analyze::extract_thumbnail_pixels(p, &Default::default()))).unwrap_or_else(|_| "panic".into());
        let prev = std::panic::catch_unwind(|| dims(rawler::analyze::extract_preview_pixels(p, &Default::default()))).unwrap_or_else(|_| "panic".into());
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        println!("{name:<34} {mb:>9.1}   {thumb:<14} {prev:<14}");
    }
}

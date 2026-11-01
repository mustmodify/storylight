//! What does the thumbnail path make of one file? (#841, the merged HDR DNG whose tile stayed blank)
//!
//! For each file: `thumbnail_jpeg` at 320 and 1024 px (what the grid and the preview ask for): its size in bytes and the
//! picture's size, or the error, and whether the error counts as a failure to read the file. Read-only on the photos.

fn main() {
    storylight_ingest::install_panic_filter();
    for arg in std::env::args().skip(1) {
        for px in [320u32, 1024] {
            let t = std::time::Instant::now();
            let r = std::panic::catch_unwind(|| storylight_ingest::thumbnail_jpeg(&arg, px));
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            match r {
                Ok(Ok(bytes)) => {
                    let dims = image::load_from_memory(&bytes).map(|i| format!("{}x{}", i.width(), i.height())).unwrap_or_else(|e| format!("not a picture: {e}"));
                    println!("{arg} @{px}: ok, {} bytes, {dims}, {ms:.0} ms", bytes.len());
                }
                Ok(Err(e)) => println!("{arg} @{px}: ERROR (read failure: {}): {e:#}  [{ms:.0} ms]", storylight_ingest::is_read_failure(&e)),
                Err(_) => println!("{arg} @{px}: PANIC"),
            }
        }
    }
}

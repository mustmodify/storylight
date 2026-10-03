//! Copy a photo to the Windows clipboard (#682, JW: Ctrl+C on the current photo).
//!
//! The photo as Storylight shows it, edits and crop included, at the rendered cache's size (2560 px on the long edge):
//! `rendered::render` gives it, usually from the cache. One picture in two forms, so every app finds one it reads: the
//! bitmap (CF_DIB: Paint, Word, Outlook) and the registered "PNG" format (browsers, Office, Slack). No file.
//!
//! The encoders are pure and tested alone; only [`set_clipboard`] touches the real clipboard, and its test is
//! `#[ignore]`d so a test run never overwrites the user's clipboard.

use serde::Serialize;

use crate::CatalogState;

/// CF_DIB: a device-independent bitmap, as `BITMAPINFOHEADER` followed by the rows.
const CF_DIB: u32 = 8;

/// What the copy answers: the picture's size, for the toast.
#[derive(Serialize)]
pub struct Copied {
    pub width: u32,
    pub height: u32,
}

/// `rgb` (3 bytes a pixel, top row first) as a CF_DIB: a 40-byte `BITMAPINFOHEADER`, then 24-bit BGR rows, bottom row
/// first, each padded to a multiple of 4 bytes.
pub fn dib_from_rgb(rgb: &[u8], w: u32, h: u32) -> Vec<u8> {
    let stride = ((w as usize * 3) + 3) & !3;
    let image_size = stride * h as usize;
    let mut out = Vec::with_capacity(40 + image_size);
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(w as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&(h as i32).to_le_bytes()); // biHeight: positive, rows go bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&24u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression: BI_RGB
    out.extend_from_slice(&(image_size as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&2835i32.to_le_bytes()); // biXPelsPerMeter (72 dpi)
    out.extend_from_slice(&2835i32.to_le_bytes()); // biYPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant
    for y in (0..h as usize).rev() {
        let row = &rgb[y * w as usize * 3..(y + 1) * w as usize * 3];
        for px in row.chunks_exact(3) {
            out.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        out.resize(out.len() + (stride - w as usize * 3), 0);
    }
    out
}

/// `rgb` as a PNG (lossless).
pub fn png_from_rgb(rgb: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Put the picture on the clipboard in both forms, replacing what is there. The clipboard belongs to one program at a
/// time, so a busy one is tried again a few times.
#[cfg(windows)]
pub fn set_clipboard(dib: &[u8], png: &[u8]) -> Result<(), String> {
    use windows::core::w;
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalFree, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    fn global(bytes: &[u8]) -> Result<HGLOBAL, String> {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| format!("out of memory ({e})"))?;
            let p = GlobalLock(h);
            if p.is_null() {
                let _ = GlobalFree(Some(h));
                return Err("could not lock memory".into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
            let _ = GlobalUnlock(h);
            Ok(h)
        }
    }

    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if !opened {
            return Err("another program is using the clipboard".into());
        }
        let result = (|| {
            EmptyClipboard().map_err(|e| format!("could not clear the clipboard ({e})"))?;
            // Once SetClipboardData succeeds the clipboard owns the memory; until then it is ours to free.
            let dib_mem = global(dib)?;
            if let Err(e) = SetClipboardData(CF_DIB, Some(HANDLE(dib_mem.0))) {
                let _ = GlobalFree(Some(dib_mem));
                return Err(format!("could not write the bitmap ({e})"));
            }
            let png_format = RegisterClipboardFormatW(w!("PNG"));
            if png_format != 0 {
                let png_mem = global(png)?;
                if SetClipboardData(png_format, Some(HANDLE(png_mem.0))).is_err() {
                    let _ = GlobalFree(Some(png_mem));
                }
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
pub fn set_clipboard(_dib: &[u8], _png: &[u8]) -> Result<(), String> {
    Err("copying a photo to the clipboard works on Windows only".into())
}

/// The photo as shown, drawn if need be, as `(rgb, width, height)`.
fn photo_rgb(cat: &storylight_catalog::Catalog, path: &str) -> Result<(Vec<u8>, u32, u32), String> {
    let (jpeg, _cached) = crate::rendered::render(cat, path, crate::rendered::LONG_EDGE)?;
    let img = image::load_from_memory(&jpeg).map_err(|e| format!("could not read the drawn picture ({e})"))?.to_rgb8();
    let (w, h) = img.dimensions();
    Ok((img.into_raw(), w, h))
}

/// `photo_clipboard_set { path }`: copy the photo, with its edits, to the clipboard. Off the window thread: drawing an
/// uncached photo takes a moment.
#[tauri::command]
pub async fn photo_clipboard_set(cat: tauri::State<'_, CatalogState>, path: String) -> Result<Copied, String> {
    let cat = cat.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (rgb, w, h) = photo_rgb(&cat, &path)?;
        set_clipboard(&dib_from_rgb(&rgb, w, h), &png_from_rgb(&rgb, w, h)?)?;
        crate::applog::proc(&format!("copied to the clipboard: {} ({w} x {h})", crate::applog::base(&path)));
        Ok(Copied { width: w, height: h })
    })
    .await
    .map_err(|e| format!("the copy did not finish ({e})"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3 x 2 picture: the top row red, green, blue; the bottom row white, black, grey.
    fn picture() -> Vec<u8> {
        vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 128, 128, 128]
    }

    #[test]
    fn the_bitmap_has_a_valid_header_and_bottom_up_padded_bgr_rows() {
        let dib = dib_from_rgb(&picture(), 3, 2);
        let u32_at = |o: usize| u32::from_le_bytes(dib[o..o + 4].try_into().unwrap());
        let i32_at = |o: usize| i32::from_le_bytes(dib[o..o + 4].try_into().unwrap());
        assert_eq!(u32_at(0), 40, "BITMAPINFOHEADER");
        assert_eq!((i32_at(4), i32_at(8)), (3, 2), "width and a positive height (bottom-up)");
        assert_eq!(u16::from_le_bytes([dib[12], dib[13]]), 1, "one plane");
        assert_eq!(u16::from_le_bytes([dib[14], dib[15]]), 24, "24 bits a pixel");
        assert_eq!(u32_at(16), 0, "BI_RGB");
        // a row of 3 pixels is 9 bytes, padded to 12
        assert_eq!(u32_at(20), 24, "biSizeImage: two rows of 12");
        assert_eq!(dib.len(), 40 + 24);
        let rows = &dib[40..];
        // the bottom row of the picture comes first, in BGR: white, black, grey, then 3 bytes of padding
        assert_eq!(&rows[..12], &[255, 255, 255, 0, 0, 0, 128, 128, 128, 0, 0, 0]);
        // then the top row: red, green, blue as BGR
        assert_eq!(&rows[12..], &[0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn a_row_that_is_already_a_multiple_of_four_bytes_is_not_padded() {
        let rgb = vec![10u8; 4 * 3];
        let dib = dib_from_rgb(&rgb, 4, 1);
        assert_eq!(dib.len(), 40 + 12);
    }

    #[test]
    fn the_png_round_trips_through_the_image_crate() {
        let png = png_from_rgb(&picture(), 3, 2).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let back = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(back.dimensions(), (3, 2));
        assert_eq!(back.into_raw(), picture());
    }

    /// Writes the REAL clipboard, so a test run must not do it unasked: `cargo test -- --ignored clipboard_holds`.
    #[test]
    #[ignore = "overwrites the clipboard of whoever runs it"]
    #[cfg(windows)]
    fn the_real_clipboard_holds_the_bitmap_and_the_png() {
        use windows::core::w;
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW};
        use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
        let dib = dib_from_rgb(&picture(), 3, 2);
        let png = png_from_rgb(&picture(), 3, 2).unwrap();
        set_clipboard(&dib, &png).unwrap();
        unsafe {
            OpenClipboard(None).unwrap();
            let png_format = RegisterClipboardFormatW(w!("PNG"));
            assert!(IsClipboardFormatAvailable(CF_DIB).is_ok() && IsClipboardFormatAvailable(png_format).is_ok(), "both forms are on it");
            let read = |format: u32| {
                let h = GetClipboardData(format).unwrap();
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u8;
                let bytes = std::slice::from_raw_parts(p, GlobalSize(g)).to_vec();
                let _ = GlobalUnlock(g);
                bytes
            };
            assert_eq!(&read(CF_DIB)[..dib.len()], &dib[..]);
            assert_eq!(&read(png_format)[..png.len()], &png[..]);
            let _ = CloseClipboard();
        }
    }
}

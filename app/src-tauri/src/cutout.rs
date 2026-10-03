//! A hole in the viewport's native window for something the page draws over the photo (#683).
//!
//! The Develop photo is a child window that paints above every HTML element, so the command
//! palette (which hovers over the page elsewhere) cannot be drawn over it. Instead the window gets
//! a region: its own rectangle minus the palette's, and the page shows through the hole. The photo
//! does not move or resize.
//!
//! Both commands that feed this (`set_viewport_rect`, `set_viewport_cutout`) are plain commands,
//! which Tauri runs on the window's thread, and `SetWindowRgn` is called from there: a call from
//! another thread would be sent to a window thread that may be busy (window_thread_commands.rs).
//! A new rectangle re-applies the hole, since it is kept relative to the window.

use std::sync::Mutex;

/// A rectangle in the page's CSS pixels: x, y, w, h.
pub type Rect = (f64, f64, f64, f64);

struct State {
    hwnd: isize,
    rect: Option<Rect>,
    cut: Option<Rect>,
    /// The region is currently set, so clearing is only done when there is something to clear.
    set: bool,
}

static STATE: Mutex<State> = Mutex::new(State { hwnd: 0, rect: None, cut: None, set: false });

/// The window's pixel rectangle for a CSS rectangle, rounded the way `place_window` rounds it.
fn device_rect(r: Rect, scale: f64) -> (i32, i32, i32, i32) {
    (
        (r.0 * scale).round() as i32,
        (r.1 * scale).round() as i32,
        ((r.2 * scale).round() as i32).max(1),
        ((r.3 * scale).round() as i32).max(1),
    )
}

/// The hole in window coordinates (left, top, right, bottom, in device pixels), or `None` when
/// the window is hidden or the cut-out does not touch it. Pure, so the arithmetic is tested.
pub fn hole(rect: Option<Rect>, cut: Option<Rect>, scale: f64) -> Option<(i32, i32, i32, i32)> {
    let rect = rect.filter(|r| r.2 > 0.0 && r.3 > 0.0)?;
    let cut = cut.filter(|c| c.2 > 0.0 && c.3 > 0.0)?;
    let (wx, wy, ww, wh) = device_rect(rect, scale);
    let (cx, cy, cw, ch) = device_rect(cut, scale);
    let left = (cx - wx).max(0);
    let top = (cy - wy).max(0);
    let right = (cx - wx + cw).min(ww);
    let bottom = (cy - wy + ch).min(wh);
    (right > left && bottom > top).then_some((left, top, right, bottom))
}

/// Remember the viewport's window handle (set once, at startup).
pub fn init(hwnd: isize) {
    STATE.lock().unwrap().hwnd = hwnd;
}

/// The viewport moved or was resized (or hidden: a zero size): the hole follows it.
pub fn set_rect(rect: Rect) {
    let mut s = STATE.lock().unwrap();
    s.rect = Some(rect);
    apply(&mut s);
}

/// The palette's rectangle, or `None` when it closes.
pub fn set_cut(cut: Option<Rect>) {
    let mut s = STATE.lock().unwrap();
    s.cut = cut;
    apply(&mut s);
}

#[cfg(windows)]
fn apply(s: &mut State) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, RGN_DIFF};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    if s.hwnd == 0 {
        return;
    }
    let hwnd = HWND(s.hwnd as *mut _);
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
    match hole(s.rect, s.cut, scale) {
        Some((l, t, r, b)) => {
            let (_, _, ww, wh) = device_rect(s.rect.expect("a hole needs a rectangle"), scale);
            unsafe {
                let whole = CreateRectRgn(0, 0, ww, wh);
                let cut = CreateRectRgn(l, t, r, b);
                CombineRgn(Some(whole), Some(whole), Some(cut), RGN_DIFF);
                let _ = DeleteObject(cut.into());
                // The window owns `whole` from here.
                SetWindowRgn(hwnd, Some(whole), true);
            }
            s.set = true;
        }
        None if s.set => {
            unsafe { SetWindowRgn(hwnd, None, true) };
            s.set = false;
        }
        None => {}
    }
}

#[cfg(not(windows))]
fn apply(_: &mut State) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hole_is_the_cut_out_in_window_coordinates() {
        let rect = Some((0.0, 100.0, 800.0, 600.0));
        let cut = Some((0.0, 44.0, 800.0, 200.0)); // the palette: its list reaches down into the photo
        assert_eq!(hole(rect, cut, 1.0), Some((0, 0, 800, 144)));
        assert_eq!(hole(rect, Some((50.0, 150.0, 100.0, 30.0)), 1.0), Some((50, 50, 150, 80)));
    }

    #[test]
    fn the_hole_scales_with_the_monitor_and_stays_inside_the_window() {
        let rect = Some((10.0, 10.0, 100.0, 100.0));
        assert_eq!(hole(rect, Some((0.0, 0.0, 500.0, 40.0)), 1.5), Some((0, 0, 150, 45)));
    }

    #[test]
    fn no_hole_when_the_strip_misses_the_photo_or_the_photo_is_hidden() {
        let rect = Some((0.0, 100.0, 800.0, 600.0));
        assert_eq!(hole(rect, Some((0.0, 44.0, 800.0, 40.0)), 1.0), None, "the strip ends above the photo");
        assert_eq!(hole(rect, None, 1.0), None, "closed");
        assert_eq!(hole(Some((0.0, 0.0, 0.0, 0.0)), Some((0.0, 44.0, 800.0, 40.0)), 1.0), None, "hidden");
        assert_eq!(hole(None, Some((0.0, 44.0, 800.0, 40.0)), 1.0), None, "no rectangle yet");
    }
}

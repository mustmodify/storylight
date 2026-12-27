//! Remove's pointer (#1168): a real Windows pointer in the shape of the brush, a thin white circle with a dark edge, as wide as the spot a click would
//! place. The system moves it without a redraw, so it keeps up with the hand on a slow PC. The page says how wide (`set_viewport_cursor`); the photo
//! window serves it on WM_SETCURSOR. It is made on a thread of its own: a big one is a million pixels to draw.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, SetCursor, HCURSOR, HICON, ICONINFO};

use crate::applog;
use crate::spawn::{spawn_named, Kind, Prio};

/// The narrowest and widest circle drawn, in the window's pixels: 12% of the long edge of a photo filling a 4K screen is about 460.
const SIZES: std::ops::RangeInclusive<u32> = 3..=1024;

/// Room round the circle for its dark edge.
const MARGIN: u32 = 3;

/// Below this width the circle gets a mark at its centre.
const MARK_BELOW: u32 = 24;

/// The pointer's picture for a circle `d` pixels wide: the side of the square, and its pixels top row first as 0xAARRGGBB (alpha not multiplied in).
fn pixels(d: u32) -> (u32, Vec<u32>) {
    let side = d + 2 * MARGIN;
    let (mid, radius) = (side as f32 / 2.0, d as f32 / 2.0);
    let mut out = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let r = (x as f32 + 0.5 - mid).hypot(y as f32 + 0.5 - mid);
            // how far this pixel is from a line: the circle itself, and on a small one the dot at the centre
            let mut off = (r - radius).abs();
            if d < MARK_BELOW {
                off = off.min((r - 0.5).max(0.0));
            }
            let white = (1.25 - off).clamp(0.0, 1.0);
            let dark = (2.25 - off).clamp(0.0, 1.0) * 0.75;
            let alpha = white + dark * (1.0 - white);
            let grey = if alpha > 0.0 { (255.0 * white / alpha).round() as u32 } else { 0 };
            out.push(((alpha * 255.0).round() as u32) << 24 | grey << 16 | grey << 8 | grey);
        }
    }
    (side, out)
}

/// A pointer for a circle `d` pixels wide, its hot spot at the centre; `None` when Windows refuses it.
fn create(d: u32) -> Option<HCURSOR> {
    let (side, px) = pixels(d);
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: side as i32,
        biHeight: -(side as i32), // top row first
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    };
    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: a 32-bit DIB of side x side holds exactly `px.len()` u32s; both bitmaps are copied by CreateIconIndirect and deleted here.
    unsafe {
        let colour = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, px.len());
        // the 1-bit mask is all zeros: the colour bitmap's alpha decides what shows
        let zeros = vec![0u8; (side.div_ceil(16) * 2 * side) as usize];
        let mask = CreateBitmap(side as i32, side as i32, 1, 1, Some(zeros.as_ptr() as *const c_void));
        let icon = ICONINFO { fIcon: false.into(), xHotspot: side / 2, yHotspot: side / 2, hbmMask: mask, hbmColor: colour };
        let made = CreateIconIndirect(&icon).ok();
        let _ = DeleteObject(colour.into());
        let _ = DeleteObject(mask.into());
        made.map(|i| HCURSOR(i.0))
    }
}

/// A pointer made and not yet taken: the width asked for and its handle, 0 when Windows refused it. Cursor handles are the process's: one thread makes
/// one and another sets it.
type Ready = Arc<Mutex<Option<(u32, isize)>>>;

/// The thread that makes the pointers, so the window's thread never draws one. It makes the newest width asked for; `done` runs after each ask.
struct Builder {
    ask: Sender<u32>,
    ready: Ready,
}

impl Builder {
    fn new(make: fn(u32) -> Option<HCURSOR>, done: impl Fn() + Send + 'static) -> Builder {
        let (ask, asked) = channel::<u32>();
        let ready = Ready::default();
        let slot = ready.clone();
        let run = move || {
            let mut last = None;
            let mut refused = false;
            while let Ok(mut d) = asked.recv() {
                while let Ok(newer) = asked.try_recv() {
                    d = newer;
                }
                if last != Some(d) {
                    last = Some(d);
                    let made = make(d).map_or(0, |c| c.0 as isize);
                    if made == 0 && !refused {
                        refused = true;
                        applog::warn("viewport", &format!("Windows made no pointer {d} px wide; the crosshair shows instead"));
                    }
                    let unused = slot.lock().unwrap_or_else(|e| e.into_inner()).replace((d, made));
                    if let Some((_, c)) = unused {
                        destroy(c); // never set, so nobody holds it
                    }
                }
                done();
            }
        };
        if let Err(e) = spawn_named("brush-pointer", Kind::Infrastructure, Prio::Normal, run) {
            applog::warn("viewport", &format!("the brush pointer's thread did not start: {e}"));
        }
        Builder { ask, ready }
    }

    fn want(&self, d: u32) {
        let _ = self.ask.send(d.clamp(*SIZES.start(), *SIZES.end()));
    }
}

fn destroy(cursor: isize) {
    if cursor != 0 {
        let _ = unsafe { DestroyIcon(HICON(cursor as *mut c_void)) };
    }
}

// loose: the one pointer-making thread of the process, started at the first brush
static BUILDER: OnceLock<Builder> = OnceLock::new();

/// Ask for the circle `d` pixels wide; returns at once. `done` (the first caller's) runs on the maker's thread when there is something to show.
pub fn want(d: u32, done: fn()) {
    BUILDER.get_or_init(|| Builder::new(create, done)).want(d);
}

thread_local! {
    /// The brush pointer the photo window's thread is showing: the only one it may set, and the one it destroys when a newer one is ready.
    static SHOWN: Cell<isize> = const { Cell::new(0) };
}

/// Set the newest brush pointer that is ready (on the window's thread, from WM_SETCURSOR); false when there is none. It draws nothing and waits for
/// nothing: while a new width is still being made the last one stays.
pub fn show() -> bool {
    let fresh = BUILDER.get().and_then(|b| b.ready.try_lock().ok()?.take());
    SHOWN.with(|shown| {
        let mut gone = 0;
        if let Some((_, c)) = fresh {
            gone = shown.replace(c);
        }
        let c = shown.get();
        unsafe { SetCursor((c != 0).then_some(HCURSOR(c as *mut c_void))) };
        destroy(gone); // no longer the current one
        c != 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{GetObjectW, BITMAP};
    use windows::Win32::UI::WindowsAndMessaging::GetIconInfo;

    #[test]
    fn the_circle_is_as_wide_as_asked_white_with_a_dark_edge_and_marks_the_centre_only_when_small() {
        for d in [8u32, 36, 461] {
            let (side, px) = pixels(d);
            let mid = side / 2;
            let at = |x: u32| px[(mid * side + x) as usize];
            let (alpha, grey) = (|p: u32| p >> 24, |p: u32| p & 0xFF);
            let white: Vec<u32> = (0..side).filter(|&x| alpha(at(x)) > 200 && grey(at(x)) > 200).collect();
            let span = white.last().unwrap() - white.first().unwrap();
            assert!(span.abs_diff(d) <= 1, "{d}: the white circle spans {span}");
            let outside: Vec<u32> = (0..white[0]).map(at).collect();
            assert!(outside.iter().any(|&p| alpha(p) > 40 && grey(p) < 120), "{d}: a dark edge outside, got {outside:08x?}");
            assert_eq!(alpha(at(0)), 0, "{d}: nothing beyond the edge");
            assert_eq!(alpha(at(mid)) > 0, d < MARK_BELOW, "{d}: the centre mark");
        }
    }

    #[test]
    fn windows_makes_a_pointer_of_every_size_with_its_hot_spot_at_the_centre() {
        for d in [3u32, 36, 461, 1024] {
            let c = create(d).unwrap_or_else(|| panic!("no pointer {d} wide"));
            let mut info = ICONINFO::default();
            unsafe {
                GetIconInfo(HICON(c.0), &mut info).expect("its info");
                let mut bm = BITMAP::default();
                let n = GetObjectW(info.hbmColor.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
                assert!(n > 0);
                let side = d + 2 * MARGIN;
                assert_eq!((bm.bmWidth, bm.bmHeight, info.xHotspot, info.yHotspot), (side as i32, side as i32, side / 2, side / 2));
                let _ = DeleteObject(info.hbmColor.into());
                let _ = DeleteObject(info.hbmMask.into());
                let _ = DestroyIcon(HICON(c.0));
            }
        }
    }

    #[test]
    fn the_pointer_is_made_off_the_asking_thread_and_a_refused_width_hands_over_none() {
        let (tx, rx) = channel();
        let builder = Builder::new(create, move || tx.send(std::thread::current().id()).unwrap());
        let wait = || rx.recv_timeout(std::time::Duration::from_secs(20)).expect("made");
        builder.want(40);
        assert_ne!(wait(), std::thread::current().id());
        builder.want(5000); // nobody took the first: the newer one replaces it
        wait();
        let (d, c) = builder.ready.lock().unwrap().take().expect("one is ready");
        assert!(d == *SIZES.end() && c != 0, "{d} {c}");
        destroy(c);

        let (tx, rx) = channel();
        let none = Builder::new(|_| None, move || tx.send(()).unwrap());
        none.want(40);
        rx.recv_timeout(std::time::Duration::from_secs(20)).expect("answered");
        assert_eq!(none.ready.lock().unwrap().take(), Some((40, 0)));
    }
}

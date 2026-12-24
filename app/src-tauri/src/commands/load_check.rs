//! `photo.load.check.run` (#1158): load one finished picture [`load_check::LOADS`] times the way it is loaded now and the way it was
//! before, read each load back and count what differs from the processor's arithmetic. For the PC that speckles.
//!
//! OFF the lane: it decodes on this request's own thread and draws on devices of its own, never the window's or the render
//! thread's. Only when asked for. The log and the reply hold counts and block positions: no name, no path, no pixel.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use serde_json::json;
use storylight_pipeline::{load_check, CancelFlag, Decoded};

use crate::commands::{Ctx, Run};

pub const ID: &str = "photo.load.check.run";

const NOT_A_PICTURE: &str = "This check is for JPEG, TIFF and PNG photos: a raw is not loaded this way.";

static RUNNING: AtomicBool = AtomicBool::new(false);

struct Done;
impl Drop for Done {
    fn drop(&mut self) {
        RUNNING.store(false, SeqCst);
    }
}

pub fn run(c: &Ctx) -> Result<Run, String> {
    let path = c.msg.payload.get("path").and_then(serde_json::Value::as_str).ok_or("path is required")?;
    if RUNNING.swap(true, SeqCst) {
        return Err("A load check is already running.".into());
    }
    let _done = Done;
    let lines = check(path).map_err(|why| {
        // the reason can name the file: it goes to the person, not to the log
        crate::applog::sys("load check: did not run");
        why
    })?;
    Ok(Run::Done(json!({ "lines": lines })))
}

fn check(path: &str) -> Result<Vec<String>, String> {
    if crate::decodes_as_raw(std::path::Path::new(path)) {
        return Err(NOT_A_PICTURE.into()); // before a raw decode that would be thrown away
    }
    let decoded = crate::decode_guarded(path, None, &CancelFlag::default(), false).map_err(|e| format!("The photo could not be read: {e:#}"))?;
    let Decoded::Image(image) = decoded else { return Err(NOT_A_PICTURE.into()) };
    let depth = match image.samples {
        storylight_pipeline::Samples::Rgba8(_) => "8-bit",
        storylight_pipeline::Samples::Rgba16(_) => "16-bit",
        storylight_pipeline::Samples::LinearF16(_) => "half float",
    };
    let mut lines = vec![format!("{}x{}, {depth}, {} loads each way, tolerance {} codes", image.w, image.h, load_check::LOADS, load_check::TOLERANCE_CODES)];
    crate::applog::sys(&format!("load check: {}", lines[0]));
    let ways = load_check::run(&image, load_check::LOADS).map_err(|e| format!("The graphics card could not run the check: {e:#}"))?;
    for way in &ways {
        for line in std::iter::once(way.summary()).chain(way.details()) {
            crate::applog::sys(&format!("load check: {line}"));
            lines.push(line);
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up picture goes through the whole row: every way answers, and no line says where the file is.
    #[test]
    fn a_made_up_picture_is_checked_and_no_line_names_it() {
        if storylight_pipeline::Viewport::new_offscreen(64, 64, storylight_pipeline::TextureFormat::Rgba8Unorm).is_err() {
            eprintln!("skipping: no GPU adapter");
            return;
        }
        let dir = std::env::temp_dir().join(format!("sl-load-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("made-up-name.png");
        image::RgbImage::from_fn(301, 199, |x, y| image::Rgb([x as u8, y as u8, (x ^ y) as u8])).save(&path).unwrap();
        let lines = check(path.to_str().unwrap()).expect("check");
        assert!(lines[0].starts_with("301x199, 8-bit, 10 loads each way"), "{lines:?}");
        for way in load_check::WAYS {
            assert!(lines.iter().any(|l| l.starts_with(&format!("{way}: bad 0 of 10"))), "{way}: {lines:?}");
        }
        assert!(!lines.iter().any(|l| l.contains("made-up-name")), "{lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_row_runs_off_the_lane() {
        assert!(crate::commands::list::OFF_LANE.contains(&ID), "it decodes and waits for the GPU");
    }
}

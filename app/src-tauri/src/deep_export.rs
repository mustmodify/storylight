//! Trained denoise in an export (#933 S5): a photo whose edit says Trained denoise is exported from its denoised frame.
//!
//! The export thread (never a UI thread: CONTRIBUTING 6b) asks here for a [`DeepSource`] before it takes the engine. The cache has the photo's
//! result: it is checked against its hash and read as the export's tiles ask for it. The cache has not: when the caller may make it (an export
//! may, a contact sheet or a tool's render may not) the result is made on the spot, the whole photo, with the export row's own progress; a stop
//! leaves no `.tmp` behind. A photo that is not a raw, or whose edit does not say so, is exported exactly as before.
//!
//! When the denoise cannot be had (the model is not installed, the disk is full, the stored result fails its check) what the export does is ONE
//! decision, [`WHEN_IT_CANT_RUN`], waiting for JW's answer to question 225. Nothing else in the app knows which way it goes.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use storylight_ingest::deepcache::{DeepCache, Reader};
use storylight_pipeline::deep::DeepSource;
use storylight_pipeline::{CancelFlag, Viewport};

use crate::deep_denoise::{run_photo, Env, Outcome, Pressure, Resources};
use crate::deep_worker::{self, Real};
use crate::export::Failure;

/// What an export does with a photo whose Trained denoise cannot run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhenItCantRun {
    /// (a) Export it without the denoise, and say so in the log.
    ExportWithout,
    /// (b) Do not export that photo: it fails with the reason and nothing is written; the rest of a batch goes on.
    SkipPhoto,
}

/// THE decision (question 225, JW's, not yet answered): change this one line to change what every export does. Until he answers the safe
/// default is (b): nothing is written that the person did not ask for, and the reason is said.
pub const WHEN_IT_CANT_RUN: WhenItCantRun = WhenItCantRun::SkipPhoto;

/// How much of the cache an export may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// Never (a before/after of the untouched photo, and everything that is not a picture of the edit).
    Off,
    /// A result already in the cache, and nothing made (a sheet, a tool's render): without one the picture is drawn as before.
    IfReady,
    /// The result in the cache, or made now (an export).
    Make,
}

/// Apply [`WHEN_IT_CANT_RUN`] (or `policy`, for the tests) to a photo whose denoise could not run for `reason`.
pub fn apply_policy(policy: WhenItCantRun, src: &str, reason: &str) -> Result<Option<Arc<dyn DeepSource>>, Failure> {
    match policy {
        WhenItCantRun::ExportWithout => {
            crate::applog::warn("export", &format!("{src}: exported without the Trained denoise: {reason}"));
            Ok(None)
        }
        WhenItCantRun::SkipPhoto => Err(Failure::Failed(format!("Trained denoise could not run: {reason}"))),
    }
}

/// What asking for a photo's denoised frame came to.
pub enum Obtained {
    Source(Arc<dyn DeepSource>),
    /// Not asked to make it, and it is not there: the picture is drawn as before.
    NotMade,
    Cancelled,
    CantRun(String),
}

/// Whether the photo's denoised frame is in the cache now (a probe of the key, no read of the entry): what a kept window engine's key says, so a window
/// drawn before the result existed is not reused after it does (#1039).
pub fn is_ready(src: &str) -> bool {
    deep_worker::key_for(Path::new(src)).map(|k| deep_worker::cache().has(&k)).unwrap_or(false)
}

/// The photo's denoised frame for an export, or `None` when it is not wanted (the edit does not say so, it is not a raw, `Use::Off`) or
/// `IfReady` and not there. An Err only for a stop and for a denoise that cannot run under [`WHEN_IT_CANT_RUN`].
pub fn prepare(src: &str, on: bool, how: Use, cancel: &CancelFlag, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<Option<Arc<dyn DeepSource>>, Failure> {
    prepare_with(src, on, how, cancel, progress, WHEN_IT_CANT_RUN, &crate::decodes_as_raw, &mut |path, make, cancel, progress| obtain(path, make, cancel, progress))
}

fn prepare_with(
    src: &str,
    on: bool,
    how: Use,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
    policy: WhenItCantRun,
    is_raw: &dyn Fn(&Path) -> bool,
    get: &mut dyn FnMut(&Path, bool, &CancelFlag, &mut dyn FnMut(usize, usize) -> bool) -> Obtained,
) -> Result<Option<Arc<dyn DeepSource>>, Failure> {
    if !on || how == Use::Off || !is_raw(Path::new(src)) {
        return Ok(None);
    }
    match get(Path::new(src), how == Use::Make, cancel, progress) {
        Obtained::Source(s) => Ok(Some(s)),
        Obtained::NotMade => Ok(None),
        Obtained::Cancelled => Err(Failure::Cancelled),
        // an IfReady caller never made it, so there is nothing to fail: a stored result that is bad is as good as none
        Obtained::CantRun(_) if how == Use::IfReady => Ok(None),
        Obtained::CantRun(why) => apply_policy(policy, src, &why),
    }
}

fn obtain(path: &Path, make: bool, cancel: &CancelFlag, progress: &mut dyn FnMut(usize, usize) -> bool) -> Obtained {
    let key = match deep_worker::key_for(path) {
        Ok(k) => k,
        Err(e) => return Obtained::CantRun(format!("the photo could not be read: {e}")),
    };
    let cache = deep_worker::cache();
    if !cache.has(&key) {
        if !make {
            return Obtained::NotMade;
        }
        let Some(model) = deep_worker::model_path() else { return Obtained::CantRun("the model is not installed".to_string()) };
        match make_entry(path, &key, model, cancel, progress) {
            Ok(Outcome::Done) => {}
            Ok(Outcome::Stopped) => return Obtained::Cancelled,
            Err(e) if cancel.is_set() => {
                let _ = e;
                return Obtained::Cancelled;
            }
            Err(e) => return Obtained::CantRun(format!("{e:#}")),
        }
    }
    open_source(cache, &key)
}

/// The cache's entry for `key`, checked against its hash, as a source. A bad or vanished entry is taken away (the next ask makes it again).
pub fn open_source(cache: &DeepCache, key: &str) -> Obtained {
    match cache.open(key) {
        Ok(Some(mut reader)) => match reader.verify() {
            Ok(true) => Obtained::Source(Arc::new(SyncSource::new(reader))),
            _ => {
                let _ = cache.remove(key);
                Obtained::CantRun("the stored result failed its check".to_string())
            }
        },
        Ok(None) => Obtained::CantRun("the stored result is gone".to_string()),
        Err(e) => Obtained::CantRun(format!("the stored result could not be opened: {e}")),
    }
}

/// The cache entry as a [`DeepSource`] that reads when asked and WAITS for the read: for the export thread only (the viewport's render
/// thread uses `deep_feed::Feed`, which never waits). One window and the half-size base are held at a time.
pub struct SyncSource {
    reader: Mutex<Reader>,
    window: Mutex<Option<([u32; 4], Arc<Vec<u16>>)>>,
    base: Mutex<Option<(u32, u32, Arc<Vec<u16>>)>>,
}

impl SyncSource {
    pub fn new(reader: Reader) -> Self {
        SyncSource { reader: Mutex::new(reader), window: Mutex::new(None), base: Mutex::new(None) }
    }
}

impl DeepSource for SyncSource {
    fn window(&self, rect: [u32; 4]) -> Option<Arc<Vec<u16>>> {
        let mut held = self.window.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((r, data)) = held.as_ref() {
            if *r == rect {
                return Some(data.clone());
            }
        }
        let data = Arc::new(self.reader.lock().unwrap_or_else(|e| e.into_inner()).read_rect_rgba16(rect).ok()?);
        *held = Some((rect, data.clone()));
        Some(data)
    }

    fn base(&self) -> Option<(u32, u32, Arc<Vec<u16>>)> {
        let mut held = self.base.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((w, h, data)) = held.as_ref() {
            return Some((*w, *h, data.clone()));
        }
        let ((w, h), data) = self.reader.lock().unwrap_or_else(|e| e.into_inner()).half_rgba16().ok()?;
        let data = Arc::new(data);
        *held = Some((w, h, data.clone()));
        Some((w, h, data))
    }
}

/// The run's world while an export waits for it: it goes on whatever Develop is doing (the person asked for this picture), never pauses, and
/// stops when the export is cancelled. A full disk or a failing GPU surface as the run's own error.
pub struct ExportEnv<'a> {
    pub cancel: &'a CancelFlag,
}

impl Env for ExportEnv<'_> {
    fn stop(&self) -> bool {
        self.cancel.is_set()
    }
    fn wait_for_quiet(&self) -> bool {
        !self.stop()
    }
    fn pressure(&self) -> Pressure {
        Pressure::Clear
    }
    fn trickle(&self) {}
    fn pause_step(&self) {}
}

/// Run the whole photo into the cache on this thread with `res`: the same run the background worker makes ([`run_photo`]), under
/// [`ExportEnv`]. A stop (progress says false, or the flag is set) ends within one tile and leaves no `.tmp`.
pub fn run_inline<R: Resources>(cache: &DeepCache, key: &str, w: u32, h: u32, res: &RefCell<R>, cancel: &CancelFlag, progress: impl FnMut(usize, usize) -> bool) -> anyhow::Result<Outcome> {
    run_photo(cache, key, w, h, res, &ExportEnv { cancel }, progress)
}

fn make_entry(path: &Path, key: &str, model: PathBuf, cancel: &CancelFlag, progress: &mut dyn FnMut(usize, usize) -> bool) -> anyhow::Result<Outcome> {
    let raw = Viewport::decode_raw(path, None, cancel, false)?;
    let (w, h) = raw.frame_extent();
    let res = RefCell::new(Real::new());
    res.borrow_mut().begin(path, raw, model, cancel.clone());
    let out = run_inline(deep_worker::cache(), key, w, h, &res, cancel, progress);
    res.borrow_mut().end_photo();
    res.borrow_mut().drop_model();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use storylight_ingest::deepcache::DeepCache;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("storylight-deepexport-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// A cache entry of `w` x `h` whose value at (x, y, c) is a function of the photosite.
    fn entry(cache: &DeepCache, key: &str, w: u32, h: u32) {
        let mut writer = cache.writer(key, w, h).unwrap();
        for y in 0..h {
            let row: Vec<f32> = (0..w).flat_map(|x| (0..3).map(move |c| (x + 2 * y + c) as f32 / 256.0)).collect();
            writer.write_rows(&row).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn the_sync_source_gives_what_the_entry_holds_a_window_and_the_half_size_base() {
        let d = dir("sync");
        let cache = DeepCache::new(d.clone(), 1 << 30);
        entry(&cache, "k", 16, 12);
        let Obtained::Source(src) = open_source(&cache, "k") else { panic!("a good entry is a source") };
        let win = src.window([2, 3, 4, 2]).expect("a window");
        assert_eq!(win.len(), 4 * 2 * 4);
        let f16 = |v: f32| storylight_ingest::deepcache::f32_to_f16(v);
        assert_eq!(win[0], f16((2 + 2 * 3) as f32 / 256.0), "the first texel's red is the entry's value at (2, 3)");
        assert_eq!(win[3], 0x3c00, "alpha is one");
        assert_eq!(src.window([2, 3, 4, 2]).unwrap(), win, "asked again for the same rectangle: the same");
        assert!(src.window([14, 0, 4, 2]).is_none(), "a window outside the frame is None, not a wait");
        let (bw, bh, base) = src.base().expect("the base");
        assert_eq!((bw, bh, base.len()), (8, 6, 8 * 6 * 4));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_stored_result_that_fails_its_check_is_a_cant_run_and_is_taken_away() {
        let d = dir("bad");
        let cache = DeepCache::new(d.clone(), 1 << 30);
        entry(&cache, "k", 16, 12);
        let file = std::fs::read_dir(&d).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "sdn")).expect("the entry file");
        let mut bytes = std::fs::read(&file).unwrap();
        let at = bytes.len() / 2;
        bytes[at] ^= 0xff;
        std::fs::write(&file, bytes).unwrap();
        assert!(matches!(open_source(&cache, "k"), Obtained::CantRun(_)), "a flipped byte fails the hash");
        assert!(!cache.has("k"), "and the entry is gone: the next ask makes it again");
        assert!(matches!(open_source(&cache, "k"), Obtained::CantRun(_)), "a missing entry is a cant-run too");
        let _ = std::fs::remove_dir_all(d);
    }

    /// The ONE decision: each answer of question 225 is a different result of the same call, and a photo that is not wanted never reaches it.
    #[test]
    fn what_a_photo_that_cant_be_denoised_does_is_one_switch() {
        let raw = "x.cr3";
        let is_raw = |p: &Path| p.extension().is_some_and(|e| e == "cr3");
        let mut cant = |_: &Path, _: bool, _: &CancelFlag, _: &mut dyn FnMut(usize, usize) -> bool| Obtained::CantRun("the disk is full".to_string());
        let (cancel, mut progress) = (CancelFlag::default(), |_: usize, _: usize| true);
        let skip = prepare_with(raw, true, Use::Make, &cancel, &mut progress, WhenItCantRun::SkipPhoto, &is_raw, &mut cant);
        assert!(matches!(&skip, Err(Failure::Failed(m)) if m.contains("the disk is full")), "(b) the photo fails and says why");
        let without = prepare_with(raw, true, Use::Make, &cancel, &mut progress, WhenItCantRun::ExportWithout, &is_raw, &mut cant);
        assert!(matches!(without, Ok(None)), "(a) the photo goes on without it");
        for how in [Use::Off, Use::IfReady] {
            for policy in [WhenItCantRun::SkipPhoto, WhenItCantRun::ExportWithout] {
                assert!(matches!(prepare_with(raw, true, how, &cancel, &mut progress, policy, &is_raw, &mut cant), Ok(None)), "{how:?}: no failure (nothing was made, nothing to fail)");
            }
        }
        assert!(matches!(prepare_with(raw, false, Use::Make, &cancel, &mut progress, WhenItCantRun::SkipPhoto, &is_raw, &mut cant), Ok(None)), "the edit does not say so: nothing is asked");
        assert!(matches!(prepare_with("x.jpg", true, Use::Make, &cancel, &mut progress, WhenItCantRun::SkipPhoto, &is_raw, &mut cant), Ok(None)), "not a raw: nothing is asked");
        let mut stopped = |_: &Path, _: bool, _: &CancelFlag, _: &mut dyn FnMut(usize, usize) -> bool| Obtained::Cancelled;
        assert!(matches!(prepare_with(raw, true, Use::Make, &cancel, &mut progress, WhenItCantRun::ExportWithout, &is_raw, &mut stopped), Err(Failure::Cancelled)), "a stop is a stop under either answer");
        assert_eq!(WHEN_IT_CANT_RUN, WhenItCantRun::SkipPhoto, "the placeholder until JW answers 225");
    }

    /// MEASUREMENT (the Code Reviewer's condition 4): the real export of one real raw with Trained denoise on, the cache empty (the inline run is
    /// part of it), then again with the result in the cache; and the same photo with the switch off. Prints the three times and how far the
    /// picture moved. `STORYLIGHT_DEEP_RAW` (a copy on E:), `STORYLIGHT_DEEP_OUT` (an empty folder for the cache and the files), the model.
    #[test]
    #[ignore = "GPU, DirectML model and a real raw on E:"]
    fn a_real_raw_exports_through_the_inline_denoise_and_then_from_the_cache() {
        let _lock = crate::export::engine_test_lock();
        let (raw_path, out) = (PathBuf::from(std::env::var("STORYLIGHT_DEEP_RAW").expect("STORYLIGHT_DEEP_RAW")), PathBuf::from(std::env::var("STORYLIGHT_DEEP_OUT").expect("STORYLIGHT_DEEP_OUT")));
        let _redirect = storylight_ingest::localdata::redirect_local_data(out.join("data"));
        std::fs::create_dir_all(out.join("dest")).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&out.join("c.slcat"), None).unwrap();
        let src = storylight_ingest::pathkey::canon(&raw_path.to_string_lossy());
        let cancel = CancelFlag::default();
        let mut time = |label: &str, json: &str, dest: &str| {
            cat.develop_set(&src, json).unwrap();
            let t = std::time::Instant::now();
            let mut last = 0;
            let done = crate::export::develop_photo_for_measurement(&cat, &src, &cancel, &mut |d, total| {
                if d % 50 == 0 && d != last {
                    last = d;
                    eprintln!("  {label}: tile {d}/{total} after {:.0} s", t.elapsed().as_secs_f32());
                }
                true
            })
            .expect("the export");
            eprintln!("{label}: {:.1} s, {}x{}", t.elapsed().as_secs_f32(), done.w, done.h);
            let _ = dest;
            done
        };
        let off = time("off", r#"{"trained_denoise":false}"#, "off");
        let first = time("on, inline run + export", r#"{"trained_denoise":true}"#, "on1");
        let second = time("on, from the cache", r#"{"trained_denoise":true}"#, "on2");
        assert_eq!(first.rgb, second.rgb, "the same result from the cache as from the inline run");
        if let Some(dir) = std::env::var_os("STORYLIGHT_DEEP_PPM") {
            // for a side-by-side: both pictures as binary PPM (a viewer or a script makes the sizes and crops; nothing here goes in git)
            for (name, img) in [("off", &off), ("on", &first)] {
                let mut bytes = format!("P6\n{} {}\n255\n", img.w, img.h).into_bytes();
                bytes.extend_from_slice(&img.rgb);
                std::fs::write(PathBuf::from(&dir).join(format!("{name}.ppm")), bytes).unwrap();
            }
        }
        let moved = off.rgb.iter().zip(&first.rgb).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() as f64 / off.rgb.len() as f64;
        eprintln!("mean code difference, off vs on: {moved:.3}");
        let mean = |img: &storylight_pipeline::ExportImage, c: usize| img.rgb.iter().skip(c).step_by(3).map(|v| *v as u64).sum::<u64>() as f64 / (img.rgb.len() / 3) as f64;
        for (c, name) in ["red", "green", "blue"].iter().enumerate() {
            eprintln!("{name}: mean level off {:.3}, on {:.3}", mean(&off, c), mean(&first, c));
        }
        // where the shift is: 64 x 64 blocks, each block's mean of every channel off and on, binned by the block's OFF luma (a block mean has no
        // noise to speak of, so the bins are not chosen by the noise they then lose)
        let (w, h) = (first.w as usize, first.h as usize);
        let edges = [0.0f64, 8.0, 24.0, 48.0, 96.0, 160.0, 256.0];
        let mut bins = vec![(0u32, [0f64; 3], [0f64; 3]); edges.len() - 1];
        for by in (0..h - 63).step_by(64) {
            for bx in (0..w - 63).step_by(64) {
                let (mut a, mut b) = ([0f64; 3], [0f64; 3]);
                for y in by..by + 64 {
                    for x in bx..bx + 64 {
                        let i = (y * w + x) * 3;
                        for c in 0..3 {
                            a[c] += off.rgb[i + c] as f64;
                            b[c] += first.rgb[i + c] as f64;
                        }
                    }
                }
                let (a, b) = (a.map(|v| v / 4096.0), b.map(|v| v / 4096.0));
                let luma = 0.2126 * a[0] + 0.7152 * a[1] + 0.0722 * a[2];
                if let Some(k) = edges.windows(2).position(|e| luma >= e[0] && luma < e[1]) {
                    bins[k].0 += 1;
                    for c in 0..3 {
                        bins[k].1[c] += a[c];
                        bins[k].2[c] += b[c];
                    }
                }
            }
        }
        let total = bins.iter().map(|b| b.0).sum::<u32>().max(1);
        for (k, (n, a, b)) in bins.iter().enumerate() {
            let m = |v: &[f64; 3]| v.map(|x| (x / (*n).max(1) as f64 * 10.0).round() / 10.0);
            eprintln!("blocks of luma {:>3}..{:<3} ({:>4.1}% of the frame): off {:?} on {:?}", edges[k], edges[k + 1], 100.0 * *n as f64 / total as f64, m(a), m(b));
        }
        assert!(moved > 0.05, "the denoise changed the picture");
    }

    /// A model that costs nothing, on a frame that is all zero: what matters here is how the run ends.
    struct Nothing;
    impl Resources for Nothing {
        fn strip(&mut self, r: [u32; 4]) -> Result<Vec<f32>> {
            Ok(vec![0.0; r[2] as usize * r[3] as usize * 3])
        }
        fn denoise(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
            Ok(tile.to_vec())
        }
        fn release(&mut self) {}
    }

    /// A stop at the 3rd tile (700 x 600 is 4 tiles) ends the inline run, hands back Stopped and leaves nothing in the cache folder: no entry, no `.tmp`.
    #[test]
    fn a_cancel_at_tile_three_leaves_no_entry_and_no_tmp() {
        let d = dir("cancel");
        let cache = DeepCache::new(d.clone(), 1 << 30);
        let cancel = CancelFlag::default();
        let mut asked = 0;
        let out = run_inline(&cache, "k", 700, 600, &RefCell::new(Nothing), &cancel, |done, _| {
            asked += 1;
            done < 2 // the export row says stop when it is asked before the 3rd tile
        })
        .unwrap();
        assert_eq!(out, Outcome::Stopped);
        assert!(!cache.has("k"));
        let left: Vec<_> = std::fs::read_dir(&d).map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name()).collect()).unwrap_or_default();
        assert!(left.is_empty(), "nothing is left in the cache folder: {left:?}");
        // the same run, not stopped, makes the entry
        let done = run_inline(&cache, "k", 700, 600, &RefCell::new(Nothing), &cancel, |_, _| true).unwrap();
        assert_eq!(done, Outcome::Done);
        assert!(cache.has("k"));
        let _ = std::fs::remove_dir_all(d);
    }
}

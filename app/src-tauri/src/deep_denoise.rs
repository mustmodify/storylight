#![allow(dead_code)] // the worker (S4c part 2) and the feed (S4d) call it
//! The deep-denoise task's core (#933 S4c): one photo, from its raw to a finished cache entry, and the rules it keeps while it runs.
//!
//! Everything the task needs from the machine is behind two small traits so the rules can be tested without a GPU, a model or a clock:
//! [`Resources`] (the GPU engine that demosaics a strip, the model that denoises a tile, and letting both go) and [`Env`] (Develop's input
//! clock, the health band, the stop flag, a sleep). The real ones are in the worker below; the tests use fakes.
//!
//! The rules (the Code Reviewer's and the Tech Lead's rulings for #933 (d)):
//! * before EVERY tile: stop? then wait until Develop has been quiet ([`crate::develop_input`]), then look at the health band: Orange
//!   spaces the tile out (the health trickle), Red PAUSES the photo and lets the engine and the model go (Red is often memory pressure: no
//!   ~460 MB of graphics memory held through a pause of unknown length); the rows already written stay in the cache's `.tmp` and the
//!   tile row being accumulated stays in RAM, and when the band clears the engine is taken again, the raw loaded again, and the run goes on
//!   with the very next tile; the result is the one an uninterrupted run makes, to the bit.
//! * a NEW photo is not started above Yellow ([`may_start`]).
//! * a stop (the photo was removed, the setting turned off, the app is quitting) ends the run within one tile, or within one poll of a
//!   pause or a wait, and the cache's writer is dropped: the `.tmp` is deleted.
//! * no tile holds a GPU permit (the model runs on DirectML on its own); a strip holds one, around its demosaic and readback only, which
//!   is [`Resources::strip`]'s business.

use std::cell::RefCell;

use anyhow::Result;
use storylight_ingest::deepcache::DeepCache;
use storylight_vision::denoise::{denoise_streamed, Denoiser, Stopped};

/// How often a pause looks at the stop flag and the health band again.
pub const POLL_MS: u64 = 50;

/// What the machine's health says to a running photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressure {
    /// Green or Yellow (or no sample yet): go on.
    Clear,
    /// Orange: go on, a tile at a time with the health trickle between.
    Orange,
    /// Red, or the disk is full: pause and let go of the engine.
    Red,
}

/// What the run asks of the world around it.
pub trait Env {
    /// Has the run been told to stop (removed, turned off, the app is quitting)?
    fn stop(&self) -> bool;
    /// Block until Develop has been quiet for its 500 ms ([`crate::develop_input::wait_for_quiet`]); false = stopped while waiting.
    fn wait_for_quiet(&self) -> bool;
    fn pressure(&self) -> Pressure;
    /// The Orange spacing between tiles.
    fn trickle(&self);
    /// Sleep [`POLL_MS`] (a pause's step).
    fn pause_step(&self);
}

/// What the run needs from the GPU and the model.
pub trait Resources {
    /// Demosaic rows of the sensor frame: `rect` = [x, y, w, h] in photosites; linear RGB f32, `w * h * 3`. Takes an engine and loads the raw
    /// if there is none (the first call, or the first after [`Resources::release`]); holds the GPU permit around the demosaic only.
    fn strip(&mut self, rect: [u32; 4]) -> Result<Vec<f32>>;
    /// The model on one 512 x 512 tile of those values (opens the model if it is not open).
    fn denoise(&mut self, tile: &[f32]) -> Result<Vec<f32>>;
    /// Let go of the engine and the model: their graphics memory is free when this returns.
    fn release(&mut self);
    /// Where the next tile's pixels come from in the frame (the mean restore reads the sensor's own values there).
    fn tile_origin(&mut self, _map: &storylight_vision::restore::TileMap) {}
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The cache has the result.
    Done,
    /// Stopped: nothing is left in the cache for this photo (the `.tmp` is gone).
    Stopped,
}

/// A new photo starts only when the machine is at Yellow or better.
pub fn may_start(env: &impl Env) -> bool {
    !env.stop() && env.pressure() == Pressure::Clear
}

/// The model, as the tiler sees it, through the shared resources.
struct Model<'a, R: Resources>(&'a RefCell<R>);

impl<R: Resources> Denoiser for Model<'_, R> {
    fn denoise_tile(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
        self.0.borrow_mut().denoise(tile)
    }
    fn tile_origin(&mut self, map: &storylight_vision::restore::TileMap) {
        self.0.borrow_mut().tile_origin(map);
    }
}

/// What to do before a tile: false = stop. See the module's rules.
fn before_tile<R: Resources>(env: &impl Env, res: &RefCell<R>) -> bool {
    if env.stop() || !env.wait_for_quiet() {
        return false;
    }
    match env.pressure() {
        Pressure::Clear => {}
        Pressure::Orange => env.trickle(),
        Pressure::Red => {
            res.borrow_mut().release();
            loop {
                env.pause_step();
                if env.stop() {
                    return false;
                }
                if env.pressure() != Pressure::Red {
                    break;
                }
            }
        }
    }
    !env.stop()
}

/// Denoise one photo into the cache under `key`: a sensor frame of `w` x `h` photosites. `progress(tiles done, tiles in all)` after each tile
/// (false stops it). An error is the run's (a disk or model failure); the `.tmp` is gone then too.
pub fn run_photo<R: Resources>(
    cache: &DeepCache,
    key: &str,
    w: u32,
    h: u32,
    res: &RefCell<R>,
    env: &impl Env,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Outcome> {
    let mut writer = cache.writer(key, w, h)?;
    let mut model = Model(res);
    let ran = denoise_streamed(
        &mut model,
        w as usize,
        h as usize,
        |y0, n| res.borrow_mut().strip([0, y0 as u32, w, n as u32]),
        |_, rows| writer.write_rows(rows).map_err(Into::into),
        || before_tile(env, res),
        &mut progress,
    );
    match ran {
        Ok(()) => {
            writer.finish()?;
            Ok(Outcome::Done)
        }
        Err(e) if e.downcast_ref::<Stopped>().is_some() => Ok(Outcome::Stopped), // the writer drops here: the .tmp goes
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use storylight_vision::denoise::{denoise_tiled, Rgb32};

    /// A frame whose values are a function of the photosite, so any strip can be made on demand.
    fn pixel(x: usize, y: usize, c: usize) -> f32 {
        (((x * 7 + y * 13 + c * 3) * 2654435761usize) % 1000) as f32 / 4000.0
    }

    fn frame(w: usize, h: usize) -> Rgb32 {
        let mut d = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    d.push(pixel(x, y, c));
                }
            }
        }
        Rgb32::new(w, h, d).unwrap()
    }

    /// The stand-in model: halves what it is given, plus a level that depends on nothing else, so a tile run twice or skipped shows.
    fn model(tile: &[f32]) -> Vec<f32> {
        tile.iter().map(|v| v * 0.5 + 0.01).collect()
    }

    /// An engine that is "up" only between a strip and a release, counting how often it had to be taken.
    struct Fake {
        up: bool,
        takes: usize,
        releases: usize,
        up_when_released: Vec<bool>,
        w: usize,
    }
    impl Fake {
        fn new(w: usize) -> Self {
            Fake { up: false, takes: 0, releases: 0, up_when_released: vec![], w }
        }
        fn take(&mut self) {
            if !self.up {
                self.up = true;
                self.takes += 1;
            }
        }
    }
    impl Resources for Fake {
        fn strip(&mut self, r: [u32; 4]) -> Result<Vec<f32>> {
            self.take();
            assert_eq!(r[0], 0);
            assert_eq!(r[2] as usize, self.w, "a strip is whole rows");
            let mut v = Vec::new();
            for y in r[1]..r[1] + r[3] {
                for x in 0..self.w {
                    for c in 0..3 {
                        v.push(pixel(x, y as usize, c));
                    }
                }
            }
            Ok(v)
        }
        fn denoise(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
            self.take();
            Ok(model(tile))
        }
        fn release(&mut self) {
            self.up_when_released.push(self.up);
            self.up = false;
            self.releases += 1;
        }
    }

    /// Pressure by tile number (the n-th ask), a stop after some number of asks, and a count of everything.
    struct Script {
        pressure: Box<dyn Fn(usize) -> Pressure>,
        stop_after_asks: usize,
        asks: Cell<usize>,
        quiet_waits: Cell<usize>,
        trickles: Cell<usize>,
        sleeps: Cell<usize>,
        stop_in_pause_after: usize,
    }
    impl Script {
        fn calm() -> Self {
            Script {
                pressure: Box::new(|_| Pressure::Clear),
                stop_after_asks: usize::MAX,
                asks: Cell::new(0),
                quiet_waits: Cell::new(0),
                trickles: Cell::new(0),
                sleeps: Cell::new(0),
                stop_in_pause_after: usize::MAX,
            }
        }
    }
    impl Env for Script {
        fn stop(&self) -> bool {
            self.asks.get() > self.stop_after_asks || self.sleeps.get() >= self.stop_in_pause_after
        }
        fn wait_for_quiet(&self) -> bool {
            self.asks.set(self.asks.get() + 1);
            self.quiet_waits.set(self.quiet_waits.get() + 1);
            !self.stop()
        }
        fn pressure(&self) -> Pressure {
            (self.pressure)(self.asks.get())
        }
        fn trickle(&self) {
            self.trickles.set(self.trickles.get() + 1);
        }
        fn pause_step(&self) {
            self.sleeps.set(self.sleeps.get() + 1);
        }
    }

    fn cache_dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("storylight-deepdenoise-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn file_of(dir: &std::path::Path, key: &str) -> Vec<u8> {
        std::fs::read(dir.join(format!("{key}.sdn"))).expect("the entry is there")
    }

    const W: usize = 700;
    const H: usize = 600; // 2 x 2 tiles

    /// A calm run writes what the whole-image tiler makes of the frame (through the cache's f16), asking quiet and health before every tile.
    #[test]
    fn a_calm_run_writes_the_whole_image_result_and_asks_before_every_tile() {
        let dir = cache_dir("calm");
        let cache = DeepCache::new(dir.clone(), 1 << 30);
        let (res, env) = (RefCell::new(Fake::new(W)), Script::calm());
        let mut seen = Vec::new();
        let out = run_photo(&cache, "k1", W as u32, H as u32, &res, &env, |d, t| {
            seen.push((d, t));
            true
        })
        .unwrap();
        assert_eq!(out, Outcome::Done);
        assert_eq!(seen.last(), Some(&(4, 4)));
        assert_eq!(env.quiet_waits.get(), 4, "quiet is waited for before each of the 4 tiles");
        assert_eq!(res.borrow().releases, 0);
        struct M;
        impl Denoiser for M {
            fn denoise_tile(&mut self, t: &[f32]) -> Result<Vec<f32>> {
                Ok(model(t))
            }
        }
        let want = denoise_tiled(&mut M, &frame(W, H), |_, _| true).unwrap();
        let mut r = cache.open("k1").unwrap().expect("there");
        assert!(r.verify().unwrap(), "the entry's hash holds");
        let got = r.read_rows(0, H as u32).unwrap();
        let worst = got.iter().zip(&want.data).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-3, "worst difference from the whole-image run (f16 rounding only): {worst}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Red in the middle of a photo: the engine and the model are let go (and were up when they were), the writer is kept, and on resume the
    /// engine is taken again and the run goes on: the file is the uninterrupted run's file, byte for byte.
    #[test]
    fn red_mid_photo_lets_the_engine_go_keeps_the_writer_and_gives_the_same_file() {
        let (d1, d2) = (cache_dir("steady"), cache_dir("red"));
        let (steady, reddy) = (DeepCache::new(d1.clone(), 1 << 30), DeepCache::new(d2.clone(), 1 << 30));
        let (r1, e1) = (RefCell::new(Fake::new(W)), Script::calm());
        run_photo(&steady, "k", W as u32, H as u32, &r1, &e1, |_, _| true).unwrap();

        let (r2, e2) = (RefCell::new(Fake::new(W)), Script::calm());
        // Red at the 3rd ask (the first tile of the second tile row) until 4 pause steps have passed: an env that reads the sleep count
        struct RedFor<'a>(&'a Script, usize);
        impl Env for RedFor<'_> {
            fn stop(&self) -> bool {
                self.0.stop()
            }
            fn wait_for_quiet(&self) -> bool {
                self.0.wait_for_quiet()
            }
            fn pressure(&self) -> Pressure {
                if self.0.asks.get() == 3 && self.0.sleeps.get() < self.1 {
                    Pressure::Red
                } else {
                    Pressure::Clear
                }
            }
            fn trickle(&self) {
                self.0.trickle()
            }
            fn pause_step(&self) {
                self.0.pause_step()
            }
        }
        let env = RedFor(&e2, 4);
        let out = run_photo(&reddy, "k", W as u32, H as u32, &r2, &env, |_, _| true).unwrap();
        assert_eq!(out, Outcome::Done);
        assert_eq!(r2.borrow().releases, 1, "released once, at the Red");
        assert_eq!(r2.borrow().up_when_released, vec![true], "the engine really was up when it was let go");
        assert_eq!(r2.borrow().takes, 2, "taken again after the pause: at the start and at the resume");
        assert_eq!(e2.sleeps.get(), 4, "paused for 4 steps");
        assert_eq!(file_of(&d1, "k"), file_of(&d2, "k"), "the interrupted run's file is the uninterrupted one's");
        let _ = (std::fs::remove_dir_all(d1), std::fs::remove_dir_all(d2));
    }

    /// Orange: every tile after the band turned is spaced out; nothing is released.
    #[test]
    fn orange_spaces_the_tiles_out_and_lets_nothing_go() {
        let dir = cache_dir("orange");
        let cache = DeepCache::new(dir.clone(), 1 << 30);
        let (res, mut env) = (RefCell::new(Fake::new(W)), Script::calm());
        env.pressure = Box::new(|ask| if ask >= 2 { Pressure::Orange } else { Pressure::Clear });
        run_photo(&cache, "k", W as u32, H as u32, &res, &env, |_, _| true).unwrap();
        assert_eq!(env.trickles.get(), 3, "tiles 2, 3 and 4");
        assert_eq!(res.borrow().releases, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stop ends the run within a tile, leaves no .tmp and no entry, and an error in the middle leaves none either.
    #[test]
    fn a_stop_leaves_nothing_in_the_cache() {
        let dir = cache_dir("stop");
        let cache = DeepCache::new(dir.clone(), 1 << 30);
        let (res, mut env) = (RefCell::new(Fake::new(W)), Script::calm());
        env.stop_after_asks = 2;
        let out = run_photo(&cache, "k", W as u32, H as u32, &res, &env, |_, _| true).unwrap();
        assert_eq!(out, Outcome::Stopped);
        assert!(env.asks.get() <= 3, "no more than one tile after the stop: {}", env.asks.get());
        assert!(!cache.has("k"));
        assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 0, "no .tmp left");
        // progress saying stop is a stop too
        let out = run_photo(&cache, "k", W as u32, H as u32, &RefCell::new(Fake::new(W)), &Script::calm(), |d, _| d < 2).unwrap();
        assert_eq!(out, Outcome::Stopped);
        assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The app quitting during a Red pause ends the run within one poll.
    #[test]
    fn quit_during_a_red_pause_ends_within_one_poll() {
        let dir = cache_dir("quit");
        let cache = DeepCache::new(dir.clone(), 1 << 30);
        let (res, mut env) = (RefCell::new(Fake::new(W)), Script::calm());
        env.pressure = Box::new(|ask| if ask >= 2 { Pressure::Red } else { Pressure::Clear });
        env.stop_in_pause_after = 3;
        let out = run_photo(&cache, "k", W as u32, H as u32, &res, &env, |_, _| true).unwrap();
        assert_eq!(out, Outcome::Stopped);
        assert_eq!(env.sleeps.get(), 3, "the stop was seen at the first look after it was set: one poll, not the end of the Red");
        assert!(!cache.has("k"));
        assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 0, "and the .tmp is gone");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_new_photo_starts_only_when_clear() {
        let mut env = Script::calm();
        assert!(may_start(&env));
        env.pressure = Box::new(|_| Pressure::Orange);
        assert!(!may_start(&env));
        env.pressure = Box::new(|_| Pressure::Red);
        assert!(!may_start(&env));
    }
}

//! Deep denoise (#933, S4d): the feed that gives the viewport a photo's denoised frame from the cache.
//!
//! The viewport (the render thread) asks a [`DeepSource`] for its bands a frame at a time and must never wait, so the source answers from
//! memory or says "not yet". This is that source: the first ask for a rectangle (or the working image) starts one read on the blocking pool
//! and answers `None`; when the read is stored, the render thread is nudged to draw again and the next ask is answered. The cache entry is
//! checked against its hash once, before the first read (a hash that fails removes the entry and puts the photo back on the queue).
//!
//! What it can block: nothing on the render thread (`try_lock`, no read, no wait); the page's thread is not involved; the read and the hash
//! check run on the blocking pool, one at a time per photo.

use std::io;
use std::sync::{Arc, Mutex, TryLockError, Weak};

use storylight_ingest::deepcache::Reader;
use storylight_pipeline::deep::DeepSource;

/// What the feed does to the world: injected so the rules are tested without a disk, a thread pool or a render thread.
pub struct Ports {
    /// Open the photo's cache entry (`None`: there is none, or it is not whole).
    pub open: Box<dyn Fn() -> io::Result<Option<Reader>> + Send + Sync>,
    /// Run a job off every UI thread.
    pub spawn: Box<dyn Fn(Box<dyn FnOnce() + Send>) + Send + Sync>,
    /// Ask the render thread to draw again (new data is in).
    pub wake: Box<dyn Fn() + Send + Sync>,
    /// The entry failed its hash or vanished: take it away and queue the photo again.
    pub bad: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Inner {
    loading: bool,
    verified: bool,
    /// The entry is bad or gone: every ask is `None` from now on.
    dead: bool,
    window: Option<([u32; 4], Arc<Vec<u16>>)>,
    base: Option<(u32, u32, Arc<Vec<u16>>)>,
    want_window: Option<[u32; 4]>,
    want_base: bool,
    /// A rectangle the file could not give (outside the frame): not asked for again.
    failed: Option<[u32; 4]>,
}

pub struct Feed {
    ports: Ports,
    inner: Mutex<Inner>,
    me: Weak<Feed>,
}

impl Feed {
    pub fn new(ports: Ports) -> Arc<Feed> {
        Arc::new_cyclic(|me| Feed { ports, inner: Mutex::new(Inner::default()), me: me.clone() })
    }

    /// Whether the entry was found bad (its hash failed or the file went): nothing more will come from this feed.
    pub fn is_dead(&self) -> bool {
        self.inner.lock().map_or(true, |g| g.dead)
    }

    /// Start the reading job unless one runs. Called with the lock held, so a job that has just finished is not mistaken for one that runs.
    fn kick(&self, g: &mut Inner) {
        if g.loading || g.dead {
            return;
        }
        g.loading = true;
        if let Some(me) = self.me.upgrade() {
            (self.ports.spawn)(Box::new(move || me.run()));
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn die(&self) {
        let mut g = self.lock();
        g.dead = true;
        g.loading = false;
        g.window = None;
        g.base = None;
    }

    /// The job: open, check the hash once, then read what was asked for until nothing is asked.
    fn run(&self) {
        let mut reader = match (self.ports.open)() {
            Ok(Some(r)) => r,
            _ => {
                self.die();
                (self.ports.bad)();
                (self.ports.wake)();
                return;
            }
        };
        if !self.lock().verified {
            if !matches!(reader.verify(), Ok(true)) {
                self.die();
                (self.ports.bad)();
                (self.ports.wake)();
                return;
            }
            self.lock().verified = true;
        }
        loop {
            let (window, base) = {
                let mut g = self.lock();
                let w = g.want_window.take();
                let b = std::mem::take(&mut g.want_base);
                if w.is_none() && !b {
                    g.loading = false;
                    return;
                }
                (w, b)
            };
            if let Some(rect) = window {
                match reader.read_rect_rgba16(rect) {
                    Ok(texels) => self.lock().window = Some((rect, Arc::new(texels))),
                    Err(_) => self.lock().failed = Some(rect),
                }
            }
            if base {
                if let Ok(((w, h), texels)) = reader.half_rgba16() {
                    self.lock().base = Some((w, h, Arc::new(texels)));
                }
            }
            (self.ports.wake)();
        }
    }
}

impl DeepSource for Feed {
    fn window(&self, rect: [u32; 4]) -> Option<Arc<Vec<u16>>> {
        let mut g = match self.inner.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                (self.ports.wake)(); // the job is storing: ask again next frame, do not wait for it
                return None;
            }
        };
        if g.dead || g.failed == Some(rect) {
            return None;
        }
        if let Some((r, data)) = &g.window {
            if *r == rect {
                return Some(data.clone());
            }
        }
        g.want_window = Some(rect);
        self.kick(&mut g);
        None
    }

    fn base(&self) -> Option<(u32, u32, Arc<Vec<u16>>)> {
        let mut g = match self.inner.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                (self.ports.wake)();
                return None;
            }
        };
        if g.dead {
            return None;
        }
        if let Some((w, h, data)) = &g.base {
            return Some((*w, *h, data.clone()));
        }
        g.want_base = true;
        self.kick(&mut g);
        None
    }
}

// ---- the app's own wiring ----

use std::path::Path;

/// The photo open in the viewport, and the feed made for it.
struct Open {
    app: tauri::AppHandle,
    path: String,
    gen: u64,
    feed: Option<Arc<Feed>>,
    /// The photo's edit says Trained denoise is on: only then does it get a feed (off shows the original, whatever the cache holds).
    wanted: bool,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);

fn open_lock() -> std::sync::MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The photo `path` has just been loaded into the viewport (generation `gen`): remember it, and give the viewport a feed if the cache holds a
/// result for it. Call it off the async threads (the blocking pool): it opens a file. Never touches the render thread except to send one message.
pub fn opened(app: &tauri::AppHandle, path: &str, gen: u64, wanted: bool) {
    *open_lock() = Some(Open { app: app.clone(), path: path.to_string(), gen, feed: None, wanted });
    attach(path);
}

/// The person ticked or unticked Trained denoise for `path`: if it is the open photo, a feed is made when the result is there (on), or let go (off;
/// the screen goes back to the original when the photo is loaded again, which the caller does).
pub fn set_wanted(path: &str, on: bool) {
    let gen = {
        let mut g = open_lock();
        match g.as_mut() {
            Some(o) if o.path == path => {
                if o.wanted == on && (on || o.feed.is_none()) {
                    return; // nothing changes (every save of an edit with the switch off says so)
                }
                o.wanted = on;
                if !on {
                    o.feed = None;
                }
                o.gen
            }
            _ => return,
        }
    };
    if on {
        attach(path);
    } else if let Some(app) = open_lock().as_ref().map(|o| o.app.clone()) {
        use tauri::Manager;
        app.state::<crate::AppState>().render.send(crate::render::Msg::DeepSource { gen, source: None });
    }
}

/// A photo has been denoised: if it is the one on screen, show the result.
pub fn ready(path: &str) {
    attach(path);
}

fn attach(path: &str) {
    let (app, gen) = {
        let g = open_lock();
        match g.as_ref() {
            Some(o) if o.path == path && o.feed.is_none() && o.wanted => (o.app.clone(), o.gen),
            _ => return, // another photo is open, its feed is already there, or the photo's edit has Trained denoise off
        }
    };
    let Ok(key) = crate::deep_worker::key_for(Path::new(path)) else { return };
    if !crate::deep_worker::cache().has(&key) {
        return;
    }
    let (photo, k2, k3, app2) = (path.to_string(), key.clone(), key, app.clone());
    let feed = Feed::new(Ports {
        open: Box::new(move || crate::deep_worker::cache().open(&k2)),
        spawn: Box::new(|job| {
            tauri::async_runtime::spawn_blocking(job);
        }),
        wake: Box::new(move || {
            use tauri::Manager;
            app2.state::<crate::AppState>().render.send(crate::render::Msg::Redraw);
        }),
        bad: Box::new(move || {
            let _ = crate::deep_worker::cache().remove(&k3);
            crate::deep_worker::enqueue(crate::deep_worker::Job { photo: photo.clone(), collection: String::new(), order: 0 });
        }),
    });
    {
        let mut g = open_lock();
        match g.as_mut() {
            Some(o) if o.path == path && o.gen == gen => o.feed = Some(feed.clone()),
            _ => return, // a newer photo was opened meanwhile
        }
    }
    use tauri::Manager;
    app.state::<crate::AppState>().render.send(crate::render::Msg::DeepSource { gen, source: Some(feed) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use storylight_ingest::deepcache::DeepCache;

    fn put(c: &DeepCache, key: &str, w: u32, h: u32) {
        let mut wr = c.writer(key, w, h).unwrap();
        wr.write_rows(&(0..w as usize * h as usize * 3).map(|i| (i % 50) as f32 / 10.0).collect::<Vec<_>>()).unwrap();
        wr.finish().unwrap();
    }

    struct Rig {
        feed: Arc<Feed>,
        wakes: Arc<AtomicUsize>,
        bads: Arc<AtomicUsize>,
        jobs: Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>,
        dir: std::path::PathBuf,
    }

    /// A feed on a cache of one 8 x 6 entry "k", whose jobs wait in a list until the test runs them.
    fn rig(tag: &str, corrupt: bool) -> Rig {
        let dir = std::env::temp_dir().join(format!("sl-deepfeed-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = Arc::new(DeepCache::new(dir.clone(), 1 << 30));
        put(&cache, "k", 8, 6);
        if corrupt {
            let p = dir.join("k.sdn");
            let mut b = std::fs::read(&p).unwrap();
            b[20] ^= 0x55;
            std::fs::write(&p, b).unwrap();
        }
        let (wakes, bads) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let jobs: Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>> = Arc::default();
        let (c2, w2, b2, j2) = (cache.clone(), wakes.clone(), bads.clone(), jobs.clone());
        let feed = Feed::new(Ports {
            open: Box::new(move || c2.open("k")),
            spawn: Box::new(move |j| j2.lock().unwrap().push(j)),
            wake: Box::new(move || {
                w2.fetch_add(1, SeqCst);
            }),
            bad: Box::new(move || {
                b2.fetch_add(1, SeqCst);
            }),
        });
        Rig { feed, wakes, bads, jobs, dir }
    }

    impl Rig {
        fn run_jobs(&self) -> usize {
            let jobs: Vec<_> = std::mem::take(&mut *self.jobs.lock().unwrap());
            let n = jobs.len();
            for j in jobs {
                j();
            }
            n
        }
    }

    #[test]
    fn an_ask_answers_none_at_once_starts_one_read_and_the_next_ask_has_the_data() {
        let r = rig("basic", false);
        assert!(r.feed.window([1, 1, 4, 3]).is_none(), "no read on the asking thread");
        assert!(r.feed.window([1, 1, 4, 3]).is_none());
        assert!(r.feed.base().is_none());
        assert_eq!(r.jobs.lock().unwrap().len(), 1, "one read job for all the asks");
        assert_eq!(r.run_jobs(), 1);
        assert!(r.wakes.load(SeqCst) >= 1, "the render thread is nudged when data is in");
        let w = r.feed.window([1, 1, 4, 3]).expect("the window");
        assert_eq!(w.len(), 4 * 3 * 4);
        let (bw, bh, base) = r.feed.base().expect("the base");
        assert_eq!((bw, bh, base.len()), (4, 3, 4 * 3 * 4));
        assert_eq!(r.jobs.lock().unwrap().len(), 0, "answered from memory: no new job");
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    #[test]
    fn a_new_rectangle_is_read_again_and_a_busy_lock_is_not_waited_for() {
        let r = rig("rect", false);
        assert!(r.feed.window([0, 0, 4, 3]).is_none());
        r.run_jobs();
        assert!(r.feed.window([0, 0, 4, 3]).is_some());
        assert!(r.feed.window([2, 2, 4, 3]).is_none(), "another rectangle: not there yet");
        assert_eq!(r.run_jobs(), 1);
        assert!(r.feed.window([2, 2, 4, 3]).is_some());
        // the lock held by the reading job: the ask returns at once and asks for another frame. The asks run on their own thread so a
        // feed that WAITED for the lock fails this test by timeout instead of hanging the suite.
        let held = r.feed.inner.lock().unwrap();
        let before = r.wakes.load(SeqCst);
        let (tx, rx) = std::sync::mpsc::channel();
        let feed = r.feed.clone();
        std::thread::spawn(move || {
            let _ = tx.send(feed.window([0, 0, 4, 3]).is_none() && feed.base().is_none());
        });
        let both_none = rx.recv_timeout(std::time::Duration::from_secs(3)).expect("the ask waited for the lock held by the job");
        assert!(both_none);
        assert_eq!(r.wakes.load(SeqCst), before + 2);
        drop(held);
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    #[test]
    fn a_result_that_fails_its_hash_is_dropped_and_the_photo_asked_for_again() {
        let r = rig("bad", true);
        assert!(r.feed.window([0, 0, 4, 3]).is_none());
        r.run_jobs();
        assert_eq!(r.bads.load(SeqCst), 1, "removed and requeued once");
        assert!(r.feed.is_dead());
        assert!(r.feed.window([0, 0, 4, 3]).is_none() && r.feed.base().is_none());
        assert_eq!(r.jobs.lock().unwrap().len(), 0, "a dead feed starts nothing");
        let _ = std::fs::remove_dir_all(&r.dir);
    }

    #[test]
    fn a_rectangle_outside_the_frame_is_given_up_on_not_asked_for_in_a_loop() {
        let r = rig("outside", false);
        assert!(r.feed.window([6, 0, 4, 3]).is_none());
        r.run_jobs();
        assert!(r.feed.window([6, 0, 4, 3]).is_none());
        assert_eq!(r.jobs.lock().unwrap().len(), 0, "no second job for the same bad rectangle");
        assert!(r.feed.window([0, 0, 4, 3]).is_none(), "another rectangle still works");
        assert_eq!(r.run_jobs(), 1);
        assert!(r.feed.window([0, 0, 4, 3]).is_some());
        let _ = std::fs::remove_dir_all(&r.dir);
    }
}

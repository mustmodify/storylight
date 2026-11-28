//! How often a thumbnail is decoded again because the cache's size cap evicted it (#983 D0, the Tech Lead's cap question).
//!
//! The thumbnail cache is capped (`THUMB_CACHE_MAX_BYTES`) and trimmed oldest-written first at launch. Whether the cap is right depends on one
//! number: of the thumbnails that miss, how many were evicted earlier rather than never made. So each eviction adds the entry's key hash to a
//! bounded ring (about 50,000 hashes, 400 KB), kept in a file beside the cache and not inside it (the sweep counts every file in the folder), and
//! each miss asks the ring: found = "evicted earlier", not found = "first seen". Measure-only: nothing here changes what is cached or evicted.
//! The miss path pays one set lookup under a lock the sweep also takes; the counters are atomics.

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::OnceLock;

/// How many recent evictions the ring remembers: 50,000 hashes of 8 bytes.
pub const RING_CAP: usize = 50_000;

/// A bounded memory of recently evicted keys, oldest forgotten first.
pub struct EvictRing {
    cap: usize,
    order: VecDeque<u64>,
    set: HashSet<u64>,
}

impl EvictRing {
    pub fn new(cap: usize) -> EvictRing {
        EvictRing { cap, order: VecDeque::new(), set: HashSet::new() }
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Remember an evicted key (a repeat is not added twice); past the bound, the oldest is forgotten.
    pub fn add(&mut self, hash: u64) {
        if !self.set.insert(hash) {
            return;
        }
        self.order.push_back(hash);
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
    }

    pub fn contains(&self, hash: u64) -> bool {
        self.set.contains(&hash)
    }

    /// The ring as bytes (oldest first, 8 little-endian bytes each), for its file.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.order.iter().flat_map(|h| h.to_le_bytes()).collect()
    }

    /// The ring from its file's bytes; a stray trailing part is ignored, and only the newest `cap` are kept.
    pub fn from_bytes(cap: usize, bytes: &[u8]) -> EvictRing {
        let mut ring = EvictRing::new(cap);
        for c in bytes.chunks_exact(8) {
            ring.add(u64::from_le_bytes(c.try_into().expect("chunks of 8")));
        }
        ring
    }
}

/// The key hash of a cache entry's file name (`<64 hex>.jpg`): its first 16 hex digits. None for any other name.
pub fn key_hash(file_name: &str) -> Option<u64> {
    let stem = file_name.strip_suffix(".jpg")?;
    if stem.len() < 16 || !stem.is_ascii() {
        return None;
    }
    u64::from_str_radix(&stem[..16], 16).ok()
}

/// What the cache has done this launch.
#[derive(Default)]
pub struct EvictStats {
    pub evictions: AtomicU64,
    pub bytes: AtomicU64,
    pub first_seen: AtomicU64,
    pub evicted_earlier: AtomicU64,
}

pub static STATS: EvictStats = EvictStats { evictions: AtomicU64::new(0), bytes: AtomicU64::new(0), first_seen: AtomicU64::new(0), evicted_earlier: AtomicU64::new(0) };

impl EvictStats {
    /// The launch's one line.
    pub fn line(&self) -> String {
        format!(
            "thumbnail cache: {} eviction(s), {} MB; misses: {} first seen, {} evicted earlier",
            self.evictions.load(Relaxed),
            self.bytes.load(Relaxed) / (1024 * 1024),
            self.first_seen.load(Relaxed),
            self.evicted_earlier.load(Relaxed)
        )
    }
}

/// Was this key evicted in an earlier launch (in `prior`, the ring's file as it was read) or by this launch's sweep (`this`)?
pub fn evicted_in(prior: &HashSet<u64>, this: Option<&HashSet<u64>>, hash: u64) -> bool {
    prior.contains(&hash) || this.is_some_and(|s| s.contains(&hash))
}

/// A miss for the entry `file_name`: ask the ring and count it either way. Returns whether it had been evicted earlier.
pub fn note_miss_in(ring: &EvictRing, stats: &EvictStats, file_name: &str) -> bool {
    let earlier = key_hash(file_name).is_some_and(|h| ring.contains(h));
    if earlier {
        stats.evicted_earlier.fetch_add(1, Relaxed);
    } else {
        stats.first_seen.fetch_add(1, Relaxed);
    }
    earlier
}

/// An eviction of `len` bytes of the entry `file_name`.
pub fn note_eviction_in(ring: &mut EvictRing, stats: &EvictStats, file_name: &str, len: u64) {
    stats.evictions.fetch_add(1, Relaxed);
    stats.bytes.fetch_add(len, Relaxed);
    if let Some(h) = key_hash(file_name) {
        ring.add(h);
    }
}

/// The ring's file: beside the cache's folder, never inside it.
pub fn ring_path() -> std::path::PathBuf {
    crate::localdata::local_data_dir().join("thumbs-evicted.bin")
}

pub fn load_ring(path: &Path) -> EvictRing {
    EvictRing::from_bytes(RING_CAP, &std::fs::read(path).unwrap_or_default())
}

/// Write the ring (to a temp name, then renamed over, so a crash leaves the old file).
pub fn save_ring(path: &Path, ring: &EvictRing) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, ring.to_bytes()).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// The keys evicted in earlier launches, read from the ring's file once (on the first miss), then only read: the miss path takes no lock.
static PRIOR: OnceLock<HashSet<u64>> = OnceLock::new();

/// The keys this launch's sweep evicted: set once, when the sweep is done, then only read.
static THIS_LAUNCH: OnceLock<HashSet<u64>> = OnceLock::new();

/// A thumbnail is about to be made because it was not in the cache: count it as first seen or evicted earlier. Atomics and two reads of
/// sets that never change after they are set: no lock, no I/O (but the ring's file is read once, by the first miss that finds it unread).
pub fn note_thumb_miss(file_name: &str) {
    let earlier = key_hash(file_name).is_some_and(|h| {
        let prior = PRIOR.get_or_init(|| load_ring(&ring_path()).set);
        evicted_in(prior, THIS_LAUNCH.get(), h)
    });
    if earlier {
        STATS.evicted_earlier.fetch_add(1, Relaxed);
    } else {
        STATS.first_seen.fetch_add(1, Relaxed);
    }
}

/// The sweep removed these entries (name, bytes): count them, remember their keys in the ring's file (once, here, in the sweep chore), and
/// make them known to this launch's misses.
pub fn note_thumb_evictions(removed: &[(String, u64)]) {
    if removed.is_empty() {
        return;
    }
    let mut ring = load_ring(&ring_path());
    let mut now = HashSet::new();
    for (name, len) in removed {
        note_eviction_in(&mut ring, &STATS, name, *len);
        if let Some(h) = key_hash(name) {
            now.insert(h);
        }
    }
    save_ring(&ring_path(), &ring);
    let _ = THIS_LAUNCH.set(now); // a second sweep in one launch is not expected; its keys still reach the file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(h: u64) -> String {
        format!("{h:016x}{}.jpg", "0".repeat(48))
    }

    /// An evicted key that misses later counts as evicted earlier; a never-seen key counts as first seen.
    #[test]
    fn a_miss_on_an_evicted_key_is_evicted_earlier_and_any_other_is_first_seen() {
        let (mut ring, stats) = (EvictRing::new(100), EvictStats::default());
        note_eviction_in(&mut ring, &stats, &name(0xabc), 45_000);
        assert!(note_miss_in(&ring, &stats, &name(0xabc)), "it was evicted");
        assert!(!note_miss_in(&ring, &stats, &name(0xdef)), "this one never was");
        assert_eq!((stats.evictions.load(Relaxed), stats.bytes.load(Relaxed)), (1, 45_000));
        assert_eq!((stats.first_seen.load(Relaxed), stats.evicted_earlier.load(Relaxed)), (1, 1));
    }

    /// The ring stays at its bound, the oldest forgotten first, and a repeat is not added twice.
    #[test]
    fn the_ring_stays_at_its_bound_and_forgets_the_oldest() {
        let mut ring = EvictRing::new(10);
        for h in 0..100u64 {
            ring.add(h);
        }
        ring.add(99);
        assert_eq!(ring.len(), 10);
        assert!(!ring.contains(0) && !ring.contains(89), "forgotten");
        assert!(ring.contains(90) && ring.contains(99), "the newest ten stay");
        assert_eq!(EvictRing::new(RING_CAP).to_bytes().len(), 0);
        assert_eq!(RING_CAP * 8, 400_000, "about 400 KB at the bound");
    }

    /// The ring survives a restart: its file is written and read back, and a torn trailing part is ignored.
    #[test]
    fn the_ring_is_kept_in_a_file_beside_the_cache() {
        let dir = std::env::temp_dir().join(format!("sl-evictring-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("thumbs-evicted.bin");
        let mut ring = EvictRing::new(100);
        for h in [5u64, 6, 7] {
            ring.add(h);
        }
        save_ring(&path, &ring);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(&[1, 2, 3]); // a torn write's tail
        std::fs::write(&path, bytes).unwrap();
        let back = load_ring(&path);
        assert!(back.contains(5) && back.contains(6) && back.contains(7) && back.len() == 3);
        assert!(load_ring(&dir.join("missing.bin")).is_empty(), "no file: an empty ring");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The sweep tells the counter which entries it removed (name and size), oldest written first, and the counter remembers their keys.
    #[test]
    fn the_sweep_reports_what_it_removed_and_the_ring_remembers_it() {
        let dir = std::env::temp_dir().join(format!("sl-evictsweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for h in 1..=4u64 {
            std::fs::write(dir.join(name(h)), vec![0u8; 1000]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30)); // distinct write times: oldest first
        }
        let (mut ring, stats) = (EvictRing::new(100), EvictStats::default());
        let mut removed = Vec::new();
        let (n, _) = crate::sweep_dir_collecting(&dir, 2500, None, &mut |nm, len| removed.push((nm.to_string(), len)));
        for (nm, len) in &removed {
            note_eviction_in(&mut ring, &stats, nm, *len);
        }
        assert!(n >= 1 && n == removed.len(), "every removed file is reported");
        assert_eq!(removed[0].0, name(1), "the oldest went first");
        assert!(ring.contains(1) && !ring.contains(4), "the ring knows the evicted, not the kept");
        assert!(note_miss_in(&ring, &stats, &name(1)) && !note_miss_in(&ring, &stats, &name(4)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The global miss path has no lock: it reads two sets that never change once set.
    #[test]
    fn the_miss_path_takes_no_lock() {
        let src = include_str!("evictlog.rs");
        let body = src.split("pub fn note_thumb_miss(").nth(1).unwrap().split("\n}\n").next().unwrap();
        assert!(!body.contains(".lock()") && !body.contains("Mutex"), "no lock on a miss");
    }

    /// A key evicted in an earlier launch, or by this launch's sweep, reads as evicted earlier; any other is first seen.
    #[test]
    fn evicted_in_looks_at_the_earlier_launches_and_this_ones_sweep() {
        let prior: HashSet<u64> = [1, 2].into_iter().collect();
        let this: HashSet<u64> = [3].into_iter().collect();
        assert!(evicted_in(&prior, Some(&this), 1) && evicted_in(&prior, Some(&this), 3));
        assert!(!evicted_in(&prior, Some(&this), 9) && !evicted_in(&prior, None, 3));
    }

    #[test]
    fn a_cache_file_name_gives_its_key_hash_and_anything_else_none() {
        assert_eq!(key_hash(&name(0x0123456789abcdef)), Some(0x0123456789abcdef));
        assert_eq!(key_hash("short.jpg"), None);
        assert_eq!(key_hash(&format!("{}.png", "a".repeat(64))), None);
        assert_eq!(key_hash("évé.jpg"), None, "no panic on a name that is not ASCII");
    }

    #[test]
    fn the_launch_line_says_evictions_bytes_and_both_kinds_of_miss() {
        let s = EvictStats::default();
        s.evictions.store(3, Relaxed);
        s.bytes.store(5 * 1024 * 1024, Relaxed);
        s.first_seen.store(10, Relaxed);
        s.evicted_earlier.store(2, Relaxed);
        assert_eq!(s.line(), "thumbnail cache: 3 eviction(s), 5 MB; misses: 10 first seen, 2 evicted earlier");
    }
}

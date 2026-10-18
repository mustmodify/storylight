//! A file's content key (#50): what the caches key on, so a copy of a photo (a new modified time, the same bytes) finds the
//! thumbnails, signature and analysis its original already has.
//!
//! The key is the file's size and a hash of its first and last 256 KB, written `<size in hex>-<32 hex digits>`.
//!
//! **Why not the whole file:** measured on 45 MB raws (2026-10-18): hashing the whole file is about 123 ms (disk-bound), 221 s for a
//! 1,800-frame shoot; this reads 512 KB: about 12 ms cold, under 1 ms warm.
//!
//! **Accepted weakness:** a change inside the middle of a file that leaves its size, head and tail alone is not seen. Storylight
//! never writes an original, and a file that is edited elsewhere in place changes its metadata (head) or its size; a photo whose
//! pixels alone changed in the middle would keep its old thumbnails until the cache is cleared.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Who answers [`resolve`] and [`peek`]: the app gives them the catalog's remembered keys, so a lookup is not a read of the file.
type Lookup = Box<dyn Fn(&Path) -> Option<String> + Send + Sync>;
static PROVIDER: std::sync::OnceLock<(Lookup, Lookup)> = std::sync::OnceLock::new();

/// Install the provider (once; later calls are ignored): `resolve` answers with the remembered key or hashes the file and remembers
/// it; `peek` answers only from what is remembered and never reads the file. Without a provider, [`resolve`] hashes every time and
/// [`peek`] knows nothing.
pub fn set_provider(
    resolve: impl Fn(&Path) -> Option<String> + Send + Sync + 'static,
    peek: impl Fn(&Path) -> Option<String> + Send + Sync + 'static,
) {
    let _ = PROVIDER.set((Box::new(resolve), Box::new(peek)));
}

/// The content key of `path` as the caches use it: the provider's (remembered), else computed. `None` when the file cannot be read.
/// This can read the file (~12 ms cold): the FOREGROUND does not call it for a file that has a valid entry under its older key, it
/// serves that entry and [`queue`]s the file for the background chore ([`run_queue`]).
pub fn resolve(path: &Path) -> Option<String> {
    match PROVIDER.get() {
        Some((resolve, _)) => resolve(path),
        None => {
            // No catalog (a tool, a test): remembered for the life of the process, beside the file's stamp.
            if let Some(k) = memo_get(path) {
                return Some(k);
            }
            let key = content_key(path).ok()?;
            memo_put(path, &key);
            Some(key)
        }
    }
}

/// The key of `path` if it is already remembered; never reads the file.
pub fn peek(path: &Path) -> Option<String> {
    match PROVIDER.get() {
        Some((_, peek)) => peek(path),
        None => memo_get(path),
    }
}

type Memo = std::collections::HashMap<std::path::PathBuf, (u64, u64, String)>;
static MEMO: std::sync::LazyLock<std::sync::Mutex<Memo>> = std::sync::LazyLock::new(Default::default);

fn stamp_of(path: &Path) -> Option<(u64, u64)> {
    let md = std::fs::metadata(path).ok()?;
    let mtime = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((mtime, md.len()))
}

/// Forget the in-process memory of `path`'s key (the state of a process that has not seen the file yet): for tests of the first
/// open after the switch.
#[doc(hidden)]
pub fn forget_memo(path: &Path) {
    MEMO.lock().unwrap_or_else(|e| e.into_inner()).remove(path);
}

fn memo_get(path: &Path) -> Option<String> {
    let stamp = stamp_of(path)?;
    let memo = MEMO.lock().unwrap_or_else(|e| e.into_inner());
    memo.get(path).filter(|(m, l, _)| (*m, *l) == stamp).map(|(_, _, k)| k.clone())
}

fn memo_put(path: &Path, key: &str) {
    if let Some((m, l)) = stamp_of(path) {
        MEMO.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), (m, l, key.to_string()));
    }
}

/// Files whose keys are being waited for, in order, and the ones already known to be keyed and adopted (so a collection that is read
/// again and again queues nothing it has done).
static QUEUE: std::sync::LazyLock<std::sync::Mutex<(std::collections::VecDeque<std::path::PathBuf>, std::collections::HashSet<std::path::PathBuf>)>> =
    std::sync::LazyLock::new(Default::default);
static QUEUE_WAKE: std::sync::Condvar = std::sync::Condvar::new();
static DONE: std::sync::Mutex<Option<std::collections::HashSet<std::path::PathBuf>>> = std::sync::Mutex::new(None);

/// What else adopts a file's older cache entries once its key exists (the thumbnails are always adopted; the library's records
/// register here).
type Adopter = Box<dyn Fn(&Path) + Send + Sync>;
static ADOPTERS: std::sync::Mutex<Vec<Adopter>> = std::sync::Mutex::new(Vec::new());

pub fn register_adopter(f: impl Fn(&Path) + Send + Sync + 'static) {
    ADOPTERS.lock().unwrap_or_else(|e| e.into_inner()).push(Box::new(f));
}

/// Ask for `path`'s key to be computed and its older cache entries adopted, later, off the foreground. Nothing happens for a file
/// that is already done, already queued, or whose key is already remembered.
pub fn queue(path: &Path) {
    {
        let done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        if done.as_ref().is_some_and(|d| d.contains(path)) {
            return;
        }
    }
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if q.1.contains(path) {
        return;
    }
    q.1.insert(path.to_path_buf());
    q.0.push_back(path.to_path_buf());
    QUEUE_WAKE.notify_one();
}

/// How many files are waiting.
pub fn queued() -> usize {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).0.len()
}

/// Do the chore for up to `max` queued files (`None`: all): compute each key (remembering it) and adopt its older entries. Returns how
/// many were done. The worker thread calls this one file at a time; a test calls it to run the chore.
pub fn run_queue(max: Option<usize>) -> usize {
    let mut n = 0;
    while max.map_or(true, |m| n < m) {
        let next = QUEUE.lock().unwrap_or_else(|e| e.into_inner()).0.pop_front();
        let Some(path) = next else { break };
        if resolve(&path).is_some() {
            crate::adopt_thumbs(&path);
            for a in ADOPTERS.lock().unwrap_or_else(|e| e.into_inner()).iter() {
                a(&path);
            }
        }
        DONE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(path.clone());
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).1.remove(&path);
        n += 1;
    }
    n
}

/// Start the chore's thread (`on_start` runs on it first: the app lowers its priority), one file at a time with a short rest between, so a collection of thousands of
/// files is hashed and adopted without a disk the user is waiting on being kept busy.
pub fn spawn_worker(on_start: fn()) {
    let _ = std::thread::Builder::new().name("content-keys".into()).spawn(move || {
        on_start();
        loop {
            {
                let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                while q.0.is_empty() {
                    q = QUEUE_WAKE.wait(q).unwrap_or_else(|e| e.into_inner());
                }
            }
            run_queue(Some(1));
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
    });
}

/// How much of each end of the file is hashed.
pub const END_BYTES: u64 = 256 * 1024;

/// How many keys this process has computed from file contents (not looked up): a test reads it to see a key was remembered.
pub static HASHED: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static HASHED_HERE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many keys the CALLING thread has computed from file contents: a test of the foreground rule reads it (other tests hash on
/// their own threads at the same time).
pub fn hashed_here() -> usize {
    HASHED_HERE.with(|c| c.get())
}

/// The content key of the file at `path`.
///
/// **THE RULE (Tech Lead, 2026-10-18): a cache keyed by this may only hold output that depends on the file's BYTES ALONE.** Two
/// identical copies of a photo share an entry. Anything whose output depends on per-photo state (the Develop edit, a flag, a crop,
/// a setting) must NOT be keyed by this alone: it appends a hash of that state, or keeps its own key. Today:
/// - on this key: the thumbnail cache (`thumbnail_jpeg(path, px)`: the camera's embedded preview or our unedited decode, orientation
///   from EXIF, nothing of the edit), the signature record (dhash and colour of that thumbnail, plus EXIF facts) and the analysis
///   record (sharpness, tone, tags and detections measured from the thumbnail and the models);
/// - NOT on this key: the rendered-picture cache (`rendered::rendered_key`: path, modified time, size AND the stored edit text), and
///   the multiple-exposure marker, which the thumbnail key still appends beside this key.
pub fn content_key(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; END_BYTES.min(size) as usize];
    f.read_exact(&mut buf)?;
    h.update(&buf);
    if size > END_BYTES {
        // The last END_BYTES (overlapping the head when the file is shorter than twice that, which hashes the same bytes twice:
        // still a function of the content, and the same for the same file).
        f.seek(SeekFrom::Start(size - END_BYTES))?;
        f.read_exact(&mut buf)?;
        h.update(&buf);
    }
    HASHED.fetch_add(1, Ordering::Relaxed);
    HASHED_HERE.with(|c| c.set(c.get() + 1));
    Ok(format!("{size:x}-{}", &h.finalize().to_hex()[..32]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sl-ckey-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn bytes(n: usize, seed: u8) -> Vec<u8> {
        (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
    }

    /// The same bytes under another name and modified time are the same key; a change in the size, the head or the tail is another.
    #[test]
    fn a_copy_has_the_same_key_and_a_change_at_either_end_or_in_the_size_has_another() {
        let d = dir("ends");
        let data = bytes(1_000_000, 1);
        let a = d.join("a.cr3");
        std::fs::write(&a, &data).unwrap();
        let copy = d.join("copy.cr3");
        std::fs::write(&copy, &data).unwrap();
        // the copy is newer
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&copy).unwrap().set_modified(later).unwrap();
        let key = content_key(&a).unwrap();
        assert_eq!(content_key(&copy).unwrap(), key, "a copy with a new modified time keeps its key");
        assert!(key.starts_with(&format!("{:x}-", data.len())), "{key}");

        let mut head = data.clone();
        head[10] ^= 1;
        std::fs::write(d.join("head.cr3"), &head).unwrap();
        let mut tail = data.clone();
        *tail.last_mut().unwrap() ^= 1;
        std::fs::write(d.join("tail.cr3"), &tail).unwrap();
        std::fs::write(d.join("longer.cr3"), [data.clone(), vec![0]].concat()).unwrap();
        for other in ["head.cr3", "tail.cr3", "longer.cr3"] {
            assert_ne!(content_key(&d.join(other)).unwrap(), key, "{other} is another file");
        }
        // The accepted weakness, pinned so nobody is surprised: the middle is not read.
        let mut middle = data.clone();
        middle[500_000] ^= 1;
        std::fs::write(d.join("middle.cr3"), &middle).unwrap();
        assert_eq!(content_key(&d.join("middle.cr3")).unwrap(), key, "a change in the middle is not seen");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Small files (shorter than one end, and empty) have keys too.
    #[test]
    fn a_small_or_empty_file_has_a_key() {
        let d = dir("small");
        std::fs::write(d.join("e"), b"").unwrap();
        std::fs::write(d.join("s"), b"abc").unwrap();
        std::fs::write(d.join("t"), b"abd").unwrap();
        let (e, s, t) = (content_key(&d.join("e")).unwrap(), content_key(&d.join("s")).unwrap(), content_key(&d.join("t")).unwrap());
        assert!(e.starts_with("0-") && s.starts_with("3-"), "{e} {s}");
        assert!(s != t && e != s);
        assert!(content_key(&d.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}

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

/// Who answers [`resolve`]: the app gives it the catalog's remembered keys, so a lookup is not a read of the file.
type Provider = Box<dyn Fn(&Path) -> Option<String> + Send + Sync>;
static PROVIDER: std::sync::OnceLock<Provider> = std::sync::OnceLock::new();

/// Install the provider (once; later calls are ignored). Without one, [`resolve`] hashes the file's ends every time.
pub fn set_provider(f: impl Fn(&Path) -> Option<String> + Send + Sync + 'static) {
    let _ = PROVIDER.set(Box::new(f));
}

/// The content key of `path` as the caches use it: the provider's (remembered), else computed. `None` when the file cannot be read.
pub fn resolve(path: &Path) -> Option<String> {
    match PROVIDER.get() {
        Some(p) => p(path),
        None => content_key(path).ok(),
    }
}

/// How much of each end of the file is hashed.
pub const END_BYTES: u64 = 256 * 1024;

/// How many keys this process has computed from file contents (not looked up): a test reads it to see a key was remembered.
pub static HASHED: AtomicUsize = AtomicUsize::new(0);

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

//! The deep-denoise cache (#933 (d), slice S1): one file per photo holding the denoised frame in the sensor's own values, as 16-bit floats.
//!
//! Nothing here touches the app: a folder, a key per photo, a writer that takes the frame a strip of rows at a time (so the task never holds a
//! whole frame: a 45 MP frame is 540 MB as f32), a reader that gives rows back, a size walk, and eviction.
//!
//! - **A file is a whole result or nothing.** The writer writes `<key>.sdn.tmp`, and `finish` renames it to `<key>.sdn`; a writer dropped
//!   without `finish` (a stop, an error, a panic) removes its `.tmp`. The file is a header (magic, width, height), the rows, and a 32-byte
//!   BLAKE3 of the rows; `open` checks the length, [`Reader::verify`] the hash.
//! - **f16.** The model's own output is fp16-accurate (0.03 to 0.06 codes from fp32); f16 adds a relative error of 2^-11, about 0.05%. A frame is
//!   270 MB, so 10 GB holds about 37 photos (f32 would hold 18).
//! - **Real LRU.** Opening a result for Develop sets the file's modified time to now (one metadata write per photo opened, not per row);
//!   eviction takes the oldest first, never a key the caller protects (the photo open, a result being written), and stops at 80% of the cap
//!   so the next write does not start another sweep.
//! - **How a file goes is the caller's.** The cache removes a file through the `remover` it is given. The default is `fs::remove_file`, what the
//!   thumbnail sweep does today; the app may hand it the Recycle Bin instead.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The folder under the app's local data: next to `thumbs`.
pub const FOLDER: &str = "deep-denoise";

/// The cap the plan set (JW's ruling: 10 GB).
pub const MAX_BYTES: u64 = 10 * 1024 * 1024 * 1024;

const MAGIC: &[u8; 8] = b"SLDN0001";
const HEADER: u64 = 16; // magic, width u32, height u32
const TRAILER: u64 = 32; // blake3 of the rows
const EXT: &str = "sdn";
/// 1.0 as an f16: the alpha of an Rgba16Float texel.
const ONE_F16: u16 = 0x3c00;

/// What the cache folder is, under `data` (`localdata::local_data_dir()`).
pub fn folder(data: &Path) -> PathBuf {
    data.join(FOLDER)
}

/// The version of the denoise model the results are made with (its weights and the way they are fed). A result made by another version is a
/// different key, so a new model misses and is made again. Raise it with any change to the model file, the input rule or the tiler.
pub const MODEL_VERSION: &str = "scunet-color-real-psnr-fp16-mm3d-v1";

/// THE cache key of a photo's result: the source file's canonical path, its modified time (seconds and nanoseconds since the epoch) and size,
/// and the model version. One function, so that no caller spells it another way. 32 hex characters, which [`DeepCache`] accepts as a key.
/// An edited or replaced raw, or a new model, makes another key; the old file is left for eviction.
pub fn cache_key(path: &str, mtime: SystemTime, size: u64, model_version: &str) -> String {
    let t = mtime.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let mut h = blake3::Hasher::new();
    // each part length-prefixed, so no two different parts can run together into the same bytes
    for part in [crate::pathkey::canon(path).as_bytes(), &t.as_secs().to_le_bytes(), &t.subsec_nanos().to_le_bytes(), &size.to_le_bytes(), model_version.as_bytes()] {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.finalize().to_hex()[..32].to_string()
}

/// 32-bit float to 16-bit, rounding to nearest even; beyond the f16 range it stops at the largest finite value, not infinity.
pub fn f32_to_f16(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    if v.is_nan() {
        return sign | 0x7e00;
    }
    let a = f32::from_bits(b & 0x7fff_ffff);
    if a >= 65520.0 {
        return sign | 0x7bff; // the largest finite value
    }
    if a < 1.0 / 16384.0 {
        // subnormal range (spacing 2^-24): scale and round to even
        let m = a * 16_777_216.0;
        let r = m.round_ties_even() as u32;
        return sign | r as u16;
    }
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    let man = b & 0x007f_ffff;
    let mut h = ((exp as u32) << 10) | (man >> 13);
    let rest = man & 0x1fff;
    if rest > 0x1000 || (rest == 0x1000 && (h & 1) == 1) {
        h += 1; // a carry out of the mantissa raises the exponent, which is right
    }
    sign | h as u16
}

/// 16-bit float to 32-bit.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let man = (h & 0x3ff) as u32;
    let bits = match (exp, man) {
        (0, 0) => sign,
        (0, m) => {
            // subnormal: m * 2^-24
            let f = m as f32 / 16_777_216.0;
            return if sign != 0 { -f } else { f };
        }
        (31, 0) => sign | 0x7f80_0000,
        (31, m) => sign | 0x7fc0_0000 | (m << 13),
        (e, m) => sign | ((e + 127 - 15) << 23) | (m << 13),
    };
    f32::from_bits(bits)
}

/// How a file is removed.
pub type Remover = Box<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

pub struct DeepCache {
    dir: PathBuf,
    max_bytes: u64,
    remover: Remover,
}

impl DeepCache {
    /// A cache in `dir` (made when first written) capped at `max_bytes`, removing files with `fs::remove_file`.
    pub fn new(dir: PathBuf, max_bytes: u64) -> Self {
        Self::with_remover(dir, max_bytes, Box::new(|p| fs::remove_file(p)))
    }

    pub fn with_remover(dir: PathBuf, max_bytes: u64, remover: Remover) -> Self {
        DeepCache { dir, max_bytes, remover }
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.{EXT}"))
    }

    /// A key is the photo's cache key (hex and dashes); anything that could leave the folder is refused.
    fn check_key(key: &str) -> io::Result<()> {
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("not a cache key: {key:?}")));
        }
        Ok(())
    }

    /// Is there a complete result for `key` (the right length for its header)? Reads only the header.
    pub fn has(&self, key: &str) -> bool {
        matches!(self.open_inner(key, false), Ok(Some(_)))
    }

    /// Open the result for `key` to read it, and mark it used now (the LRU). `None` when there is none or it is not whole.
    pub fn open(&self, key: &str) -> io::Result<Option<Reader>> {
        self.open_inner(key, true)
    }

    /// Like [`DeepCache::open`], marking it used at `at` (a test's clock).
    pub fn open_at(&self, key: &str, at: SystemTime) -> io::Result<Option<Reader>> {
        let r = self.open_inner(key, false)?;
        if r.is_some() {
            set_modified(&self.path(key), at)?;
        }
        Ok(r)
    }

    fn open_inner(&self, key: &str, touch: bool) -> io::Result<Option<Reader>> {
        Self::check_key(key)?;
        let path = self.path(key);
        let mut f = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let len = f.metadata()?.len();
        let mut head = [0u8; HEADER as usize];
        if len < HEADER + TRAILER || f.read_exact(&mut head).is_err() || &head[..8] != MAGIC {
            return Ok(None);
        }
        let w = u32::from_le_bytes(head[8..12].try_into().unwrap());
        let h = u32::from_le_bytes(head[12..16].try_into().unwrap());
        let rows = w as u64 * h as u64 * 3 * 2;
        if len != HEADER + rows + TRAILER {
            return Ok(None);
        }
        if touch {
            set_modified(&path, SystemTime::now())?;
        }
        Ok(Some(Reader { file: BufReader::new(f), w, h, rows_len: rows }))
    }

    /// Take one result away (a result that failed its hash is no result): the file named by `key`, nothing else. Whether there was one.
    pub fn remove(&self, key: &str) -> io::Result<bool> {
        Self::check_key(key)?;
        match (self.remover)(&self.path(key)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Start a result for `key`: a frame `w` x `h`, written with [`Writer::write_rows`] top to bottom and made real by [`Writer::finish`].
    pub fn writer(&self, key: &str, w: u32, h: u32) -> io::Result<Writer> {
        Self::check_key(key)?;
        if w == 0 || h == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a frame has a size"));
        }
        fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(format!("{key}.{EXT}.tmp"));
        let mut f = BufWriter::with_capacity(1 << 20, File::create(&tmp)?);
        f.write_all(MAGIC)?;
        f.write_all(&w.to_le_bytes())?;
        f.write_all(&h.to_le_bytes())?;
        Ok(Writer { out: Some(f), tmp, dest: self.path(key), w, h, done_rows: 0, hasher: blake3::Hasher::new() })
    }

    /// The bytes of all results (and any `.tmp` being written): what Settings shows beside the clear button. A directory walk: call it off the UI thread.
    pub fn size(&self) -> u64 {
        self.files().iter().map(|(_, n, _)| *n).sum()
    }

    /// `(modified, bytes, path)` of every file in the folder that is ours.
    fn files(&self) -> Vec<(SystemTime, u64, PathBuf)> {
        let Ok(rd) = fs::read_dir(&self.dir) else { return Vec::new() };
        rd.filter_map(|e| e.ok())
            .filter_map(|e| {
                let md = e.metadata().ok()?;
                let name = e.file_name().to_string_lossy().to_string();
                if !md.is_file() || !is_ours(&name) {
                    return None;
                }
                Some((md.modified().unwrap_or(SystemTime::UNIX_EPOCH), md.len(), e.path()))
            })
            .collect()
    }

    /// Bring the cache to 80% of its cap when it is over the cap, oldest-used first, never a key in `protect`. Returns `(files, bytes)` removed.
    /// A `.tmp` is a write in progress: it counts toward the total and is never taken.
    pub fn evict(&self, protect: &[&str]) -> (usize, u64) {
        let mut entries = self.files();
        let total: u64 = entries.iter().map(|(_, n, _)| *n).sum();
        if total <= self.max_bytes {
            return (0, 0);
        }
        let target = self.max_bytes / 5 * 4;
        entries.sort_by_key(|(t, _, _)| *t);
        let (mut removed, mut freed) = (0, 0u64);
        for (_, len, path) in entries {
            if total - freed <= target {
                break;
            }
            if !self.is_removable(&path, protect) {
                continue;
            }
            if (self.remover)(&path).is_ok() {
                removed += 1;
                freed += len;
            }
        }
        (removed, freed)
    }

    /// The clear button: every result goes (except those in `protect`), whatever the cap.
    pub fn clear(&self, protect: &[&str]) -> (usize, u64) {
        self.clear_with(protect, &*self.remover)
    }

    /// [`DeepCache::clear`] with another way to take a file away than the cache's own: the app's Clear sends them to the Recycle Bin (nothing it
    /// holds is ever deleted for good), while eviction and a result that failed its hash go through the cache's remover.
    pub fn clear_with(&self, protect: &[&str], remover: &dyn Fn(&Path) -> io::Result<()>) -> (usize, u64) {
        let (mut removed, mut freed) = (0, 0u64);
        for (_, len, path) in self.files() {
            if self.is_removable(&path, protect) && remover(&path).is_ok() {
                removed += 1;
                freed += len;
            }
        }
        (removed, freed)
    }

    /// Delete what a crash left: every `.tmp`. Call it once at start, before any writer exists.
    pub fn sweep_leftovers(&self) -> usize {
        let mut n = 0;
        for (_, _, path) in self.files() {
            if path.to_string_lossy().ends_with(".tmp") && fs::remove_file(&path).is_ok() {
                n += 1;
            }
        }
        n
    }

    fn is_removable(&self, path: &Path, protect: &[&str]) -> bool {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if path.parent() != Some(self.dir.as_path()) || !is_ours(&name) || name.ends_with(".tmp") {
            return false;
        }
        let key = name.strip_suffix(&format!(".{EXT}")).unwrap_or(&name);
        !protect.contains(&key)
    }
}

/// Is this file name one the cache itself makes: `<key>.sdn` or `<key>.sdn.tmp`, with a key [`DeepCache::check_key`] accepts? Anything else in the
/// folder (a note, a copy someone made, a folder) is not ours and is never counted, evicted or cleared (the Tech Lead's guard).
fn is_ours(name: &str) -> bool {
    let stem = name.strip_suffix(&format!(".{EXT}.tmp")).or_else(|| name.strip_suffix(&format!(".{EXT}")));
    stem.is_some_and(|k| DeepCache::check_key(k).is_ok())
}

fn set_modified(path: &Path, at: SystemTime) -> io::Result<()> {
    fs::OpenOptions::new().write(true).open(path)?.set_modified(at)
}

/// A result being written. Dropped without [`Writer::finish`], it removes its `.tmp`.
pub struct Writer {
    out: Option<BufWriter<File>>,
    tmp: PathBuf,
    dest: PathBuf,
    w: u32,
    h: u32,
    done_rows: u32,
    hasher: blake3::Hasher,
}

impl Writer {
    /// The next rows, interleaved RGB f32 (`3 * w` values a row, a whole number of rows).
    pub fn write_rows(&mut self, rows: &[f32]) -> io::Result<()> {
        let row = self.w as usize * 3;
        if rows.is_empty() || rows.len() % row != 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "write whole rows"));
        }
        let n = (rows.len() / row) as u32;
        if self.done_rows + n > self.h {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "more rows than the frame has"));
        }
        let mut bytes = Vec::with_capacity(rows.len() * 2);
        for v in rows {
            bytes.extend_from_slice(&f32_to_f16(*v).to_le_bytes());
        }
        self.hasher.update(&bytes);
        self.out.as_mut().expect("open").write_all(&bytes)?;
        self.done_rows += n;
        Ok(())
    }

    /// The frame is complete: write the hash and make the file real. An error if rows are missing.
    pub fn finish(mut self) -> io::Result<()> {
        if self.done_rows != self.h {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} of {} rows written", self.done_rows, self.h)));
        }
        let mut out = self.out.take().expect("open");
        out.write_all(self.hasher.finalize().as_bytes())?;
        out.flush()?;
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        fs::rename(&self.tmp, &self.dest)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if self.out.take().is_some() {
            let _ = fs::remove_file(&self.tmp); // a stop or an error: no half file stays
        }
    }
}

/// A whole result, open for reading.
pub struct Reader {
    file: BufReader<File>,
    w: u32,
    h: u32,
    rows_len: u64,
}

impl Reader {
    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    /// Rows `y0 .. y0 + n` as interleaved RGB f32.
    pub fn read_rows(&mut self, y0: u32, n: u32) -> io::Result<Vec<f32>> {
        if n == 0 || y0 as u64 + n as u64 > self.h as u64 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "rows outside the frame"));
        }
        let row_bytes = self.w as u64 * 3 * 2;
        self.file.seek(SeekFrom::Start(HEADER + y0 as u64 * row_bytes))?;
        let mut bytes = vec![0u8; (n as u64 * row_bytes) as usize];
        self.file.read_exact(&mut bytes)?;
        Ok(bytes.chunks_exact(2).map(|c| f16_to_f32(u16::from_le_bytes([c[0], c[1]]))).collect())
    }

    /// The window `rect` (`[x, y, w, h]`, photosites of the frame) as Rgba16Float texels, row by row: the stored f16 values with alpha 1.0, which
    /// is what the viewport's window texture holds. No float conversion: the stored bits are copied. Done on a worker thread.
    pub fn read_rect_rgba16(&mut self, rect: [u32; 4]) -> io::Result<Vec<u16>> {
        let [x, y, w, h] = rect;
        if w == 0 || h == 0 || x as u64 + w as u64 > self.w as u64 || y as u64 + h as u64 > self.h as u64 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a window outside the frame"));
        }
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        let mut bytes = vec![0u8; w as usize * 6];
        for r in 0..h as u64 {
            self.file.seek(SeekFrom::Start(HEADER + ((y as u64 + r) * self.w as u64 + x as u64) * 6))?;
            self.file.read_exact(&mut bytes)?;
            for px in bytes.chunks_exact(6) {
                out.extend_from_slice(&[u16::from_le_bytes([px[0], px[1]]), u16::from_le_bytes([px[2], px[3]]), u16::from_le_bytes([px[4], px[5]]), ONE_F16]);
            }
        }
        Ok(out)
    }

    /// The whole frame at half size (each texel the mean of a 2 x 2 block, an odd last row or column dropped) as Rgba16Float texels: the working
    /// image's replacement, so the fit view and the 100% window agree. Read in pairs of rows, so no more than a strip is in memory besides the result.
    pub fn half_rgba16(&mut self) -> io::Result<((u32, u32), Vec<u16>)> {
        let (hw, hh) = (self.w / 2, self.h / 2);
        let mut out = Vec::with_capacity(hw as usize * hh as usize * 4);
        self.file.seek(SeekFrom::Start(HEADER))?;
        let row_bytes = self.w as usize * 6;
        let mut two = vec![0u8; row_bytes * 2];
        let at = |b: &[u8], i: usize| f16_to_f32(u16::from_le_bytes([b[i * 2], b[i * 2 + 1]]));
        for _ in 0..hh {
            self.file.read_exact(&mut two)?;
            let (a, b) = two.split_at(row_bytes);
            for x in 0..hw as usize {
                for c in 0..3 {
                    let i = |dx: usize| (x * 2 + dx) * 3 + c;
                    let m = (at(a, i(0)) + at(a, i(1)) + at(b, i(0)) + at(b, i(1))) * 0.25;
                    out.push(f32_to_f16(m));
                }
                out.push(ONE_F16);
            }
            // an odd last column: its bytes are skipped by the next row's read position, which stays row aligned
        }
        Ok(((hw, hh), out))
    }

    /// Read every byte and check the hash: for a result about to be trusted after a crash or a disk error.
    pub fn verify(&mut self) -> io::Result<bool> {
        self.file.seek(SeekFrom::Start(HEADER))?;
        let mut hasher = blake3::Hasher::new();
        let mut left = self.rows_len;
        let mut buf = vec![0u8; 1 << 20];
        while left > 0 {
            let n = left.min(buf.len() as u64) as usize;
            self.file.read_exact(&mut buf[..n])?;
            hasher.update(&buf[..n]);
            left -= n as u64;
        }
        let mut stored = [0u8; 32];
        self.file.read_exact(&mut stored)?;
        Ok(hasher.finalize().as_bytes() == &stored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-deepcache-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn frame(w: u32, h: u32) -> Vec<f32> {
        (0..w as usize * h as usize * 3).map(|i| ((i * 37) % 4000) as f32 / 1000.0).collect() // 0 .. 4, past 1.0 as a white-balanced highlight is
    }

    fn put(c: &DeepCache, key: &str, w: u32, h: u32) {
        let mut wr = c.writer(key, w, h).unwrap();
        wr.write_rows(&frame(w, h)).unwrap();
        wr.finish().unwrap();
    }

    #[test]
    fn a_result_can_be_removed_by_its_key_and_only_that_one() {
        let d = dir("remove");
        let c = DeepCache::new(d.clone(), 1 << 30);
        for k in ["aa", "bb"] {
            let mut w = c.writer(k, 2, 2).unwrap();
            w.write_rows(&frame(2, 2)).unwrap();
            w.finish().unwrap();
        }
        assert!(c.remove("aa").unwrap());
        assert!(!c.has("aa") && c.has("bb"));
        assert!(!c.remove("aa").unwrap(), "already gone is not an error");
        assert!(c.remove("../x").is_err(), "a key cannot leave the folder");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn every_f16_value_survives_a_round_trip_and_the_rounding_is_within_half_a_step() {
        for h in 0..=u16::MAX {
            let v = f16_to_f32(h);
            if v.is_nan() || v.is_infinite() {
                continue;
            }
            assert_eq!(f32_to_f16(v), if v == 0.0 { h & 0x8000 } else { h }, "pattern {h:#06x} = {v}");
        }
        let mut worst = 0.0f64;
        for i in 1..200_000 {
            let v = i as f32 * 0.00031;
            let back = f16_to_f32(f32_to_f16(v));
            worst = worst.max(((back - v) / v).abs() as f64);
        }
        assert!(worst <= 1.0 / 2048.0 + 1e-9, "relative error {worst}");
        assert_eq!(f16_to_f32(f32_to_f16(1.0e6)), 65504.0, "beyond the range stops at the largest finite");
        assert_eq!(f16_to_f32(f32_to_f16(-1.0e6)), -65504.0);
        assert_eq!(f16_to_f32(f32_to_f16(0.0)), 0.0);
        assert!(f16_to_f32(f32_to_f16(1.0e-8)).abs() < 3.0e-8, "a value under half the smallest subnormal goes to zero");
    }

    #[test]
    fn a_written_frame_comes_back_to_f16_accuracy_by_rows() {
        let d = dir("roundtrip");
        let c = DeepCache::new(d.clone(), MAX_BYTES);
        let (w, h) = (37u32, 23u32);
        let f = frame(w, h);
        let mut wr = c.writer("abc-1", w, h).unwrap();
        for strip in f.chunks(w as usize * 3 * 5) {
            wr.write_rows(strip).unwrap(); // strips of 5 rows, the last of 3
        }
        wr.finish().unwrap();
        assert!(c.has("abc-1"));
        let mut r = c.open("abc-1").unwrap().unwrap();
        assert_eq!(r.size(), (w, h));
        let all = r.read_rows(0, h).unwrap();
        let worst = f.iter().zip(&all).map(|(a, b)| ((a - b) / a.max(1e-3)).abs()).fold(0.0f32, f32::max);
        assert!(worst <= 1.0 / 2048.0 + 1e-6, "{worst}");
        let mid = r.read_rows(7, 4).unwrap();
        assert_eq!(mid, all[7 * w as usize * 3..11 * w as usize * 3], "rows from the middle are the same rows");
        assert!(r.read_rows(20, 4).is_err(), "past the end");
        assert!(r.verify().unwrap());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_writer_that_is_stopped_or_incomplete_leaves_nothing_and_no_result() {
        let d = dir("stopped");
        let c = DeepCache::new(d.clone(), MAX_BYTES);
        {
            let mut wr = c.writer("k1", 10, 10).unwrap();
            wr.write_rows(&frame(10, 4)).unwrap();
            assert!(d.join("k1.sdn.tmp").exists());
        } // dropped: a stop
        assert!(!d.join("k1.sdn.tmp").exists() && !c.has("k1"));
        let mut wr = c.writer("k2", 10, 10).unwrap();
        wr.write_rows(&frame(10, 4)).unwrap();
        assert!(wr.finish().is_err(), "4 of 10 rows");
        assert!(!c.has("k2") && c.size() == 0, "no .tmp and no result");
        let mut wr = c.writer("k3", 10, 2).unwrap();
        assert!(wr.write_rows(&frame(10, 3)).is_err(), "more rows than the frame has");
        assert!(wr.write_rows(&[0.0; 7]).is_err(), "not whole rows");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_torn_or_foreign_or_flipped_file_is_not_a_result() {
        let d = dir("torn");
        let c = DeepCache::new(d.clone(), MAX_BYTES);
        put(&c, "good", 16, 8);
        let p = d.join("good.sdn");
        let bytes = fs::read(&p).unwrap();
        fs::write(d.join("short.sdn"), &bytes[..bytes.len() - 5]).unwrap();
        assert!(!c.has("short"), "cut short");
        let mut wrong = bytes.clone();
        wrong[0] = b'X';
        fs::write(d.join("magic.sdn"), &wrong).unwrap();
        assert!(!c.has("magic"), "not our magic");
        let mut flipped = bytes.clone();
        flipped[40] ^= 0x10;
        fs::write(d.join("flip.sdn"), &flipped).unwrap();
        assert!(c.has("flip"), "the length is right, so it opens");
        assert!(!c.open("flip").unwrap().unwrap().verify().unwrap(), "but verify sees the flipped bit");
        assert!(c.open("good").unwrap().unwrap().verify().unwrap());
        assert!(c.open("nothing").unwrap().is_none());
        assert!(c.has("../x") == false && c.open("../x").is_err(), "a key cannot leave the folder");
        let _ = fs::remove_dir_all(d);
    }

    /// A fake remover: remembers what it was asked to remove and does remove it.
    fn recording() -> (Remover, Arc<Mutex<Vec<String>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        (
            Box::new(move |p: &Path| {
                l.lock().unwrap().push(p.file_name().unwrap().to_string_lossy().to_string());
                fs::remove_file(p)
            }),
            log,
        )
    }

    #[test]
    fn eviction_takes_the_least_recently_used_first_to_80_percent_and_never_a_protected_key() {
        let d = dir("lru");
        let one = HEADER + 20 * 10 * 3 * 2 + TRAILER; // a 20 x 10 frame
        let (rm, log) = recording();
        let c = DeepCache::with_remover(d.clone(), one * 5 + one / 2, rm); // room for 5
        let t0 = SystemTime::now() - Duration::from_secs(1000);
        for (i, k) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
            put(&c, k, 20, 10);
            set_modified(&d.join(format!("{k}.sdn")), t0 + Duration::from_secs(i as u64)).unwrap(); // written a..f, a oldest
        }
        assert_eq!(c.size(), one * 6);
        // a is used again: it is now the newest, so b is the oldest; c is protected (it is open)
        c.open_at("a", t0 + Duration::from_secs(100)).unwrap().unwrap();
        let (n, freed) = c.evict(&["c"]);
        let target = (one * 5 + one / 2) / 5 * 4; // 80%: 4.4 files' worth, so the total has to reach 4 files
        assert!(c.size() <= target, "{} > {target}", c.size());
        assert_eq!((n, freed), (2, one * 2));
        assert_eq!(*log.lock().unwrap(), vec!["b.sdn".to_string(), "d.sdn".to_string()], "oldest first, the protected c skipped");
        assert!(c.has("a") && c.has("c") && c.has("e") && c.has("f") && !c.has("b") && !c.has("d"));
        assert_eq!(c.evict(&[]), (0, 0), "under the cap: nothing");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_write_in_progress_is_counted_and_never_evicted_and_a_crash_leftover_is_swept() {
        let d = dir("tmp");
        let c = DeepCache::new(d.clone(), 100);
        put(&c, "old", 20, 10);
        let mut wr = c.writer("new", 20, 10).unwrap();
        wr.write_rows(&frame(20, 5)).unwrap();
        c.evict(&[]);
        assert!(d.join("new.sdn.tmp").exists(), "the tmp is not taken");
        assert!(!c.has("old"), "the finished one went (over a cap of 100 bytes)");
        drop(wr);
        fs::write(d.join("crash.sdn.tmp"), b"half").unwrap();
        fs::write(d.join("other.txt"), b"not ours").unwrap();
        assert_eq!(c.sweep_leftovers(), 1);
        assert!(d.join("other.txt").exists() && !d.join("crash.sdn.tmp").exists());
        assert_eq!(c.size(), 0, "size counts only our files");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn clear_removes_every_result_except_the_protected_through_the_remover() {
        let d = dir("clear");
        let (rm, log) = recording();
        let c = DeepCache::with_remover(d.clone(), MAX_BYTES, rm);
        for k in ["a", "b", "c"] {
            put(&c, k, 8, 8);
        }
        let before = c.size();
        let (n, freed) = c.clear(&["b"]);
        assert_eq!(n, 2);
        assert_eq!(freed * 3, before * 2, "two of three equal files");
        let mut seen = log.lock().unwrap().clone();
        seen.sort();
        assert_eq!(seen, vec!["a.sdn".to_string(), "c.sdn".to_string()]);
        assert!(c.has("b"));
        // a remover that fails removes nothing and the cache does not pretend it did
        let c2 = DeepCache::with_remover(d.clone(), MAX_BYTES, Box::new(|_| Err(io::Error::other("busy"))));
        assert_eq!(c2.clear(&[]), (0, 0));
        assert!(c2.has("b"));
        let _ = fs::remove_dir_all(d);
    }

    /// The Tech Lead's guard: eviction and Clear delete only files the cache made. A stray file in the folder is left alone, whatever its age.
    #[test]
    fn eviction_and_clear_leave_stray_files_and_folders_alone() {
        let d = dir("guard");
        let c = DeepCache::new(d.clone(), 100); // over the cap at once
        put(&c, "mine", 8, 8);
        fs::write(d.join("notes here.sdn"), vec![0u8; 5000]).unwrap(); // our extension, not our key pattern
        fs::write(d.join("readme.txt"), vec![0u8; 5000]).unwrap();
        fs::write(d.join("a.b.sdn"), vec![0u8; 5000]).unwrap(); // a dot is not in the key pattern
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("sub").join("deep.sdn"), vec![0u8; 5000]).unwrap();
        let old = SystemTime::now() - Duration::from_secs(99_999);
        for n in ["notes here.sdn", "readme.txt", "a.b.sdn"] {
            set_modified(&d.join(n), old).unwrap();
        }
        assert_eq!(c.size(), fs::metadata(d.join("mine.sdn")).unwrap().len(), "strays are not counted");
        assert_eq!(c.evict(&[]).0, 1);
        put(&c, "mine", 8, 8);
        assert_eq!(c.clear(&[]).0, 1);
        for n in ["notes here.sdn", "readme.txt", "a.b.sdn"] {
            assert!(d.join(n).exists(), "{n} was deleted");
        }
        assert!(d.join("sub").join("deep.sdn").exists());
        assert_eq!(c.sweep_leftovers(), 0);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_window_and_the_half_size_frame_come_back_as_rgba16_texels() {
        let d = dir("rgba");
        let c = DeepCache::new(d.clone(), MAX_BYTES);
        let (w, h) = (10u32, 8u32);
        let f = frame(w, h);
        let mut wr = c.writer("k", w, h).unwrap();
        wr.write_rows(&f).unwrap();
        wr.finish().unwrap();
        let mut r = c.open("k").unwrap().unwrap();
        // a window from the middle: the texels are the stored f16 values with alpha 1
        let win = r.read_rect_rgba16([3, 2, 4, 3]).unwrap();
        assert_eq!(win.len(), 4 * 3 * 4);
        for yy in 0..3usize {
            for xx in 0..4usize {
                for ch in 0..3usize {
                    let want = f32_to_f16(f[((2 + yy) * w as usize + 3 + xx) * 3 + ch]);
                    assert_eq!(win[(yy * 4 + xx) * 4 + ch], want, "texel ({xx},{yy}) channel {ch}");
                }
                assert_eq!(win[(yy * 4 + xx) * 4 + 3], 0x3c00, "alpha is 1.0");
            }
        }
        assert!(r.read_rect_rgba16([8, 0, 4, 1]).is_err() && r.read_rect_rgba16([0, 0, 0, 1]).is_err(), "outside the frame / empty");
        // the half-size frame: each texel the mean of its 2 x 2 block, to f16 accuracy
        let ((hw, hh), half) = r.half_rgba16().unwrap();
        assert_eq!((hw, hh), (5, 4));
        for yy in 0..hh as usize {
            for xx in 0..hw as usize {
                for ch in 0..3usize {
                    let at = |dx: usize, dy: usize| f16_to_f32(f32_to_f16(f[((yy * 2 + dy) * w as usize + xx * 2 + dx) * 3 + ch]));
                    let mean = (at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4.0;
                    let got = f16_to_f32(half[(yy * hw as usize + xx) * 4 + ch]);
                    assert!((got - mean).abs() <= mean.abs() / 1000.0 + 1e-6, "({xx},{yy}) {ch}: {got} vs {mean}");
                }
            }
        }
        // an odd-sized frame drops its last column and row, and still reads in step
        let mut wr = c.writer("odd", 7, 5).unwrap();
        wr.write_rows(&frame(7, 5)).unwrap();
        wr.finish().unwrap();
        let ((ow, oh), odd) = c.open("odd").unwrap().unwrap().half_rgba16().unwrap();
        assert_eq!((ow, oh, odd.len()), (3, 2, 3 * 2 * 4));
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn the_key_follows_path_time_size_and_model_and_nothing_else() {
        let t = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
        let k = cache_key("E:/Shoots/A/IMG_1.CR3", t, 40_000_000, MODEL_VERSION);
        assert_eq!(k.len(), 32);
        assert!(DeepCache::check_key(&k).is_ok(), "the cache accepts its own keys");
        assert_eq!(k, cache_key("E:/Shoots/A/IMG_1.CR3", t, 40_000_000, MODEL_VERSION), "stable");
        assert_eq!(k, cache_key("e:\\shoots\\a\\img_1.cr3", t, 40_000_000, MODEL_VERSION), "one key however the path is spelled");
        assert_ne!(k, cache_key("E:/Shoots/A/IMG_2.CR3", t, 40_000_000, MODEL_VERSION), "another file");
        assert_ne!(k, cache_key("E:/Shoots/A/IMG_1.CR3", t + Duration::from_nanos(100), 40_000_000, MODEL_VERSION), "edited 100 ns later (Windows file times tick in 100 ns)");
        assert_ne!(k, cache_key("E:/Shoots/A/IMG_1.CR3", t, 40_000_001, MODEL_VERSION), "another size");
        assert_ne!(k, cache_key("E:/Shoots/A/IMG_1.CR3", t, 40_000_000, "scunet-v2"), "a new model misses");
        // parts cannot run together: moving a byte between the path and the model version changes the key
        assert_ne!(cache_key("ab", t, 1, "c"), cache_key("a", t, 1, "bc"));
    }

    #[test]
    fn opening_a_result_marks_it_used_now() {
        let d = dir("touch");
        let c = DeepCache::new(d.clone(), MAX_BYTES);
        put(&c, "k", 8, 8);
        let p = d.join("k.sdn");
        set_modified(&p, SystemTime::now() - Duration::from_secs(5000)).unwrap();
        assert!(c.has("k"));
        let old = fs::metadata(&p).unwrap().modified().unwrap();
        assert!(SystemTime::now().duration_since(old).unwrap() > Duration::from_secs(4000), "has() does not mark it");
        c.open("k").unwrap().unwrap();
        let now = fs::metadata(&p).unwrap().modified().unwrap();
        assert!(SystemTime::now().duration_since(now).unwrap() < Duration::from_secs(60), "open() does");
        let _ = fs::remove_dir_all(d);
    }
}

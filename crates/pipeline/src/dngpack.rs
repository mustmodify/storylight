//! Making a merged DNG smaller (#628): the raw plane of the file rawler writes (32-bit float, uncompressed,
//! 179 MB for a 45 MP merge) becomes half float, in 256 px tiles, each tile on the TIFF floating-point predictor
//! and Deflate: 66 MB, an error under one display code at +4 EV (measured by `examples/hdr_format_probe.rs`).
//! rawler 0.8's writer cannot write it, so the file it wrote is read and written again with the raw IFD replaced.
//!
//! Everything else in the file stays as it was: every IFD (the root, its SubIFDs, the Exif IFD) is copied entry
//! by entry with its values, the preview and the thumbnail strips byte for byte; only offsets change.
//! rawler reads the result back (its Deflate float decoder takes 16-bit tiles with predictor 3), and the
//! samples are the originals rounded to half float.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use rayon::prelude::*;

/// The tile size, a multiple of 16 as TIFF asks.
pub const TILE: usize = 256;

const T_NEW_SUBFILE: u16 = 254;
const T_WIDTH: u16 = 256;
const T_LENGTH: u16 = 257;
const T_BITS: u16 = 258;
const T_COMPRESSION: u16 = 259;
const T_STRIP_OFFSETS: u16 = 273;
const T_ROWS_PER_STRIP: u16 = 278;
const T_STRIP_COUNTS: u16 = 279;
const T_PREDICTOR: u16 = 317;
const T_TILE_WIDTH: u16 = 322;
const T_TILE_LENGTH: u16 = 323;
const T_TILE_OFFSETS: u16 = 324;
const T_TILE_COUNTS: u16 = 325;
const T_SUB_IFDS: u16 = 330;
const T_SAMPLE_FORMAT: u16 = 339;
const T_EXIF_IFD: u16 = 34665;
const T_GPS_IFD: u16 = 34853;

const SHORT: u16 = 3;
const LONG: u16 = 4;

/// What the packing did, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packed {
    pub before: u64,
    pub after: u64,
}

/// Pack the DNG at `src` into `dst` (written whole; `dst` is not touched when it fails).
pub fn pack_file(src: &Path, dst: &Path) -> Result<Packed, String> {
    let bytes = std::fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let packed = pack_bytes(&bytes)?;
    std::fs::write(dst, &packed).map_err(|e| format!("{}: {e}", dst.display()))?;
    Ok(Packed { before: bytes.len() as u64, after: packed.len() as u64 })
}

/// Pack the DNG at `path` where it is: the packed file is written beside it and renamed over it, so a failure leaves
/// the file as it was.
pub fn pack_in_place(path: &Path) -> Result<Packed, String> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".packed");
    let beside = std::path::PathBuf::from(beside);
    let done = pack_file(path, &beside).and_then(|p| std::fs::rename(&beside, path).map(|()| p).map_err(|e| e.to_string()));
    if done.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    done
}

struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    /// The value's bytes (not padded).
    data: Vec<u8>,
}

fn size_of_kind(kind: u16) -> usize {
    match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        _ => 1,
    }
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, String> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| "the file ends inside a header".to_string())
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, String> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| "the file ends inside a header".to_string())
}

/// The numbers of a SHORT or LONG entry.
fn numbers(e: &Entry) -> Vec<u32> {
    match e.kind {
        SHORT => e.data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as u32).collect(),
        LONG => e.data.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
        _ => Vec::new(),
    }
}

fn number_entry(tag: u16, kind: u16, values: &[u32]) -> Entry {
    let data = if kind == SHORT { values.iter().flat_map(|v| (*v as u16).to_le_bytes()).collect() } else { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    Entry { tag, kind, count: values.len() as u32, data }
}

struct Writer<'a> {
    src: &'a [u8],
    out: Vec<u8>,
    /// The raw plane's IFD has been found and replaced.
    packed: bool,
}

impl Writer<'_> {
    fn align(&mut self) {
        if self.out.len() % 2 == 1 {
            self.out.push(0);
        }
    }

    fn append(&mut self, data: &[u8]) -> u32 {
        self.align();
        let at = self.out.len() as u32;
        self.out.extend_from_slice(data);
        at
    }

    fn read_entries(&self, ifd: usize) -> Result<Vec<Entry>, String> {
        let n = u16_at(self.src, ifd)? as usize;
        let mut entries = Vec::with_capacity(n);
        for i in 0..n {
            let at = ifd + 2 + i * 12;
            let (tag, kind, count) = (u16_at(self.src, at)?, u16_at(self.src, at + 2)?, u32_at(self.src, at + 4)?);
            let len = size_of_kind(kind) * count as usize;
            let data = if len <= 4 {
                self.src.get(at + 8..at + 8 + len).ok_or("the file ends inside an entry")?.to_vec()
            } else {
                let off = u32_at(self.src, at + 8)? as usize;
                self.src.get(off..off + len).ok_or_else(|| format!("tag {tag}: its value lies beyond the end of the file"))?.to_vec()
            };
            entries.push(Entry { tag, kind, count, data });
        }
        Ok(entries)
    }

    /// Copy the IFD at `ifd` (and what it points to) into the output; returns where it now is.
    fn copy_ifd(&mut self, ifd: usize, follow_next: bool) -> Result<u32, String> {
        let mut entries = self.read_entries(ifd)?;
        let next_old = if follow_next { u32_at(self.src, ifd + 2 + entries.len() * 12)? as usize } else { 0 };
        // the IFDs this one points to are copied first, their new places go in the entries
        for e in entries.iter_mut() {
            if e.tag == T_SUB_IFDS {
                let olds = numbers(e);
                let mut news = Vec::new();
                for old in olds {
                    news.push(self.copy_ifd(old as usize, false)?);
                }
                *e = number_entry(T_SUB_IFDS, LONG, &news);
            } else if e.tag == T_EXIF_IFD || e.tag == T_GPS_IFD {
                let old = numbers(e).first().copied().ok_or("an IFD pointer with no value")?;
                let new = self.copy_ifd(old as usize, false)?;
                *e = number_entry(e.tag, LONG, &[new]);
            }
        }
        self.strips_or_tiles(&mut entries)?;
        entries.sort_by_key(|e| e.tag);
        // the values that do not fit in the entry, then the IFD itself
        let mut placed: Vec<[u8; 4]> = Vec::new();
        for e in &entries {
            if e.data.len() <= 4 {
                let mut v = [0u8; 4];
                v[..e.data.len()].copy_from_slice(&e.data);
                placed.push(v);
            } else {
                let off = self.append(&e.data);
                placed.push(off.to_le_bytes());
            }
        }
        let next = if next_old != 0 { self.copy_ifd(next_old, true)? } else { 0 };
        let mut block = Vec::with_capacity(6 + entries.len() * 12);
        block.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (e, v) in entries.iter().zip(&placed) {
            block.extend_from_slice(&e.tag.to_le_bytes());
            block.extend_from_slice(&e.kind.to_le_bytes());
            block.extend_from_slice(&e.count.to_le_bytes());
            block.extend_from_slice(v);
        }
        block.extend_from_slice(&next.to_le_bytes());
        Ok(self.append(&block))
    }

    /// Strip data is copied to its new place; the 32-bit float raw plane is replaced by half-float tiles.
    fn strips_or_tiles(&mut self, entries: &mut Vec<Entry>) -> Result<(), String> {
        let find = |entries: &[Entry], tag: u16| entries.iter().position(|e| e.tag == tag);
        let (Some(so), Some(sc)) = (find(entries, T_STRIP_OFFSETS), find(entries, T_STRIP_COUNTS)) else { return Ok(()) };
        let offsets = numbers(&entries[so]);
        let counts = numbers(&entries[sc]);
        if offsets.len() != counts.len() {
            return Err("strip offsets and byte counts differ in number".into());
        }
        let number = |tag: u16| find(entries, tag).and_then(|i| numbers(&entries[i]).first().copied());
        let float32 = number(T_BITS) == Some(32) && number(T_SAMPLE_FORMAT) == Some(3) && number(T_COMPRESSION) == Some(1);
        if float32 {
            let (w, h) = (number(T_WIDTH).ok_or("the raw has no width")? as usize, number(T_LENGTH).ok_or("the raw has no length")? as usize);
            if self.samples_per_pixel(entries) != 1 {
                return Err("only a one-sample-per-pixel raw plane is packed".into());
            }
            let mut plane = Vec::with_capacity(w * h * 4);
            for (o, c) in offsets.iter().zip(&counts) {
                plane.extend_from_slice(self.src.get(*o as usize..(*o + *c) as usize).ok_or("a strip lies beyond the end of the file")?);
            }
            if plane.len() < w * h * 4 {
                return Err(format!("the raw plane holds {} bytes, {} are needed", plane.len(), w * h * 4));
            }
            let tiles = pack_plane(&plane[..w * h * 4], w, h);
            let mut tile_offsets = Vec::new();
            let mut tile_counts = Vec::new();
            for t in &tiles {
                tile_offsets.push(self.append(t));
                tile_counts.push(t.len() as u32);
            }
            entries.retain(|e| ![T_STRIP_OFFSETS, T_STRIP_COUNTS, T_ROWS_PER_STRIP, T_BITS, T_COMPRESSION, T_PREDICTOR].contains(&e.tag));
            entries.push(number_entry(T_BITS, SHORT, &[16]));
            entries.push(number_entry(T_COMPRESSION, SHORT, &[8]));
            entries.push(number_entry(T_PREDICTOR, SHORT, &[3]));
            entries.push(number_entry(T_TILE_WIDTH, LONG, &[TILE as u32]));
            entries.push(number_entry(T_TILE_LENGTH, LONG, &[TILE as u32]));
            entries.push(number_entry(T_TILE_OFFSETS, LONG, &tile_offsets));
            entries.push(number_entry(T_TILE_COUNTS, LONG, &tile_counts));
            self.packed = true;
            return Ok(());
        }
        // any other strips (the preview, the thumbnail) are copied as they are
        let mut new_offsets = Vec::new();
        for (o, c) in offsets.iter().zip(&counts) {
            let strip = self.src.get(*o as usize..(*o + *c) as usize).ok_or("a strip lies beyond the end of the file")?.to_vec();
            new_offsets.push(self.append(&strip));
        }
        entries[so] = number_entry(T_STRIP_OFFSETS, LONG, &new_offsets);
        Ok(())
    }

    fn samples_per_pixel(&self, entries: &[Entry]) -> usize {
        entries.iter().find(|e| e.tag == 277).and_then(|e| numbers(e).first().copied()).unwrap_or(1) as usize
    }
}

/// The TIFF floating-point predictor (3) for one row of 16-bit samples: the bytes of every sample regrouped by
/// significance (most significant first), then each byte replaced by its difference from the one before.
fn predict_row16(row: &[u8], out: &mut Vec<u8>) {
    let n = row.len() / 2;
    let start = out.len();
    out.resize(start + row.len(), 0);
    for x in 0..n {
        out[start + x] = row[x * 2 + 1];
        out[start + n + x] = row[x * 2];
    }
    for i in (start + 1..out.len()).rev() {
        out[i] = out[i].wrapping_sub(out[i - 1]);
    }
}

/// The plane (little-endian `f32`, `w` x `h`) as Deflate-compressed half-float tiles, row-major, each tile
/// `TILE` x `TILE` (the edge ones padded with zeros).
fn pack_plane(plane: &[u8], w: usize, h: usize) -> Vec<Vec<u8>> {
    let (across, down) = (w.div_ceil(TILE), h.div_ceil(TILE));
    (0..across * down)
        .into_par_iter()
        .map(|t| {
            let (tx, ty) = ((t % across) * TILE, (t / across) * TILE);
            let mut row = vec![0u8; TILE * 2];
            let mut predicted = Vec::with_capacity(TILE * TILE * 2);
            for y in 0..TILE {
                row.iter_mut().for_each(|b| *b = 0);
                if ty + y < h {
                    for x in 0..TILE.min(w - tx) {
                        let i = ((ty + y) * w + tx + x) * 4;
                        let v = f32::from_le_bytes([plane[i], plane[i + 1], plane[i + 2], plane[i + 3]]);
                        row[x * 2..x * 2 + 2].copy_from_slice(&half::f16::from_f32(v).to_bits().to_le_bytes());
                    }
                }
                predict_row16(&row, &mut predicted);
            }
            let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
            z.write_all(&predicted).expect("a Vec takes the bytes");
            z.finish().expect("a Vec takes the bytes")
        })
        .collect()
}

/// [`pack_file`] on bytes: the packed file, or why it cannot be (not a little-endian TIFF, no 32-bit float
/// raw plane, one that was packed already).
pub fn pack_bytes(src: &[u8]) -> Result<Vec<u8>, String> {
    if src.len() < 8 || &src[..4] != b"II\x2a\x00" {
        return Err("not a little-endian TIFF/DNG".into());
    }
    let first = u32_at(src, 4)? as usize;
    let mut w = Writer { src, out: vec![b'I', b'I', 42, 0, 0, 0, 0, 0], packed: false };
    let root = w.copy_ifd(first, true)?;
    if !w.packed {
        return Err("no uncompressed 32-bit float raw plane in the file (already packed, or not a merge)".into());
    }
    w.out[4..8].copy_from_slice(&root.to_le_bytes());
    Ok(w.out)
}

/// What the tiles of a packed file hold, for tests and checks: every sample of the plane as `f32` (from half),
/// found through the IFD tags alone. `None` when the file has no packed raw plane.
pub fn read_packed(file: &[u8]) -> Option<(usize, usize, Vec<f32>)> {
    use std::io::Read;
    let w = Writer { src: file, out: Vec::new(), packed: false };
    let mut ifds = vec![u32_at(file, 4).ok()? as usize];
    let mut seen = 0;
    while let Some(ifd) = ifds.pop() {
        seen += 1;
        if seen > 64 {
            return None;
        }
        let entries = w.read_entries(ifd).ok()?;
        let n = |tag: u16| entries.iter().find(|e| e.tag == tag).and_then(|e| numbers(e).first().copied());
        if let Some(subs) = entries.iter().find(|e| e.tag == T_SUB_IFDS) {
            ifds.extend(numbers(subs).into_iter().map(|o| o as usize));
        }
        if n(T_COMPRESSION) == Some(8) && n(T_BITS) == Some(16) && n(T_PREDICTOR) == Some(3) {
            let (width, height) = (n(T_WIDTH)? as usize, n(T_LENGTH)? as usize);
            let offsets = numbers(entries.iter().find(|e| e.tag == T_TILE_OFFSETS)?);
            let counts = numbers(entries.iter().find(|e| e.tag == T_TILE_COUNTS)?);
            let across = width.div_ceil(TILE);
            let mut plane = vec![0f32; width * height];
            for (t, (o, c)) in offsets.iter().zip(&counts).enumerate() {
                let mut inflated = Vec::new();
                flate2::read::ZlibDecoder::new(file.get(*o as usize..(*o + *c) as usize)?).read_to_end(&mut inflated).ok()?;
                let (tx, ty) = ((t % across) * TILE, (t / across) * TILE);
                for y in 0..TILE {
                    let mut row = inflated[y * TILE * 2..(y + 1) * TILE * 2].to_vec();
                    for i in 1..row.len() {
                        row[i] = row[i].wrapping_add(row[i - 1]);
                    }
                    for x in 0..TILE {
                        if tx + x < width && ty + y < height {
                            let bits = u16::from_le_bytes([row[TILE + x], row[x]]);
                            plane[(ty + y) * width + tx + x] = half::f16::from_bits(bits).to_f32();
                        }
                    }
                }
            }
            return Some((width, height, plane));
        }
    }
    None
}

/// The tags of every IFD of the file by path ("0", "0/330.0"...), for tests that say nothing else changed.
pub fn tag_map(file: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let w = Writer { src: file, out: Vec::new(), packed: false };
    let mut out = BTreeMap::new();
    let mut stack = vec![("0".to_string(), u32_at(file, 4)? as usize)];
    while let Some((path, ifd)) = stack.pop() {
        for e in w.read_entries(ifd)? {
            match e.tag {
                T_SUB_IFDS => {
                    for (i, o) in numbers(&e).into_iter().enumerate() {
                        stack.push((format!("{path}/{}.{i}", e.tag), o as usize));
                    }
                }
                T_EXIF_IFD | T_GPS_IFD => stack.push((format!("{path}/{}", e.tag), numbers(&e)[0] as usize)),
                T_STRIP_OFFSETS | T_TILE_OFFSETS | T_STRIP_COUNTS | T_TILE_COUNTS => {}
                _ => {
                    out.insert(format!("{path}#{}", e.tag), e.data);
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian TIFF built by hand: an IFD is its entries (values over four bytes are put after it).
    struct Build {
        out: Vec<u8>,
    }

    impl Build {
        fn new() -> Self {
            Build { out: vec![b'I', b'I', 42, 0, 0, 0, 0, 0] }
        }

        fn data(&mut self, d: &[u8]) -> u32 {
            if self.out.len() % 2 == 1 {
                self.out.push(0);
            }
            let at = self.out.len() as u32;
            self.out.extend_from_slice(d);
            at
        }

        fn ifd(&mut self, entries: Vec<Entry>) -> u32 {
            let mut entries = entries;
            entries.sort_by_key(|e| e.tag);
            let placed: Vec<[u8; 4]> = entries
                .iter()
                .map(|e| {
                    if e.data.len() <= 4 {
                        let mut v = [0u8; 4];
                        v[..e.data.len()].copy_from_slice(&e.data);
                        v
                    } else {
                        self.data(&e.data).to_le_bytes()
                    }
                })
                .collect();
            let mut block = (entries.len() as u16).to_le_bytes().to_vec();
            for (e, v) in entries.iter().zip(&placed) {
                block.extend_from_slice(&e.tag.to_le_bytes());
                block.extend_from_slice(&e.kind.to_le_bytes());
                block.extend_from_slice(&e.count.to_le_bytes());
                block.extend_from_slice(v);
            }
            block.extend_from_slice(&0u32.to_le_bytes());
            self.data(&block)
        }
    }

    fn ascii(tag: u16, s: &str) -> Entry {
        let mut data = s.as_bytes().to_vec();
        data.push(0);
        Entry { tag, kind: 2, count: data.len() as u32, data }
    }

    /// A DNG-shaped file: the root IFD (a description, the SubIFDs), the raw IFD (`w` x `h` 32-bit float, uncompressed,
    /// in strips of `rows` rows) and a preview IFD with one strip of bytes that are not a picture but must come back.
    fn float_dng(w: usize, h: usize, rows: usize, sample: impl Fn(usize, usize) -> f32) -> (Vec<u8>, Vec<u8>) {
        let mut b = Build::new();
        let preview_strip: Vec<u8> = (0..300).map(|i| (i * 7 % 251) as u8).collect();
        let mut strips = Vec::new();
        for y0 in (0..h).step_by(rows) {
            let mut s = Vec::new();
            for y in y0..(y0 + rows).min(h) {
                for x in 0..w {
                    s.extend_from_slice(&sample(x, y).to_le_bytes());
                }
            }
            strips.push(s);
        }
        let (mut offsets, mut counts) = (Vec::new(), Vec::new());
        for s in &strips {
            offsets.push(b.data(s));
            counts.push(s.len() as u32);
        }
        let raw = b.ifd(vec![
            number_entry(T_NEW_SUBFILE, LONG, &[0]),
            number_entry(T_WIDTH, LONG, &[w as u32]),
            number_entry(T_LENGTH, LONG, &[h as u32]),
            number_entry(T_BITS, SHORT, &[32]),
            number_entry(T_COMPRESSION, SHORT, &[1]),
            number_entry(262, SHORT, &[34892]),
            number_entry(T_STRIP_OFFSETS, LONG, &offsets),
            number_entry(277, SHORT, &[1]),
            number_entry(T_ROWS_PER_STRIP, LONG, &[rows as u32]),
            number_entry(T_STRIP_COUNTS, LONG, &counts),
            number_entry(T_SAMPLE_FORMAT, SHORT, &[3]),
            number_entry(50717, LONG, &[1]),
            ascii(50708, "a unique camera model name that is long"),
        ]);
        let po = b.data(&preview_strip);
        let preview = b.ifd(vec![
            number_entry(T_NEW_SUBFILE, LONG, &[1]),
            number_entry(T_WIDTH, LONG, &[10]),
            number_entry(T_LENGTH, LONG, &[10]),
            number_entry(T_BITS, SHORT, &[8]),
            number_entry(T_COMPRESSION, SHORT, &[7]),
            number_entry(T_STRIP_OFFSETS, LONG, &[po]),
            number_entry(T_STRIP_COUNTS, LONG, &[preview_strip.len() as u32]),
        ]);
        let exif = b.ifd(vec![ascii(37510, "a user comment well over four bytes")]);
        let root = b.ifd(vec![ascii(270, "Storylight HDR merge of a, b, c"), number_entry(T_SUB_IFDS, LONG, &[raw, preview]), number_entry(T_EXIF_IFD, LONG, &[exif])]);
        b.out[4..8].copy_from_slice(&root.to_le_bytes());
        (b.out, preview_strip)
    }

    fn scene(x: usize, y: usize) -> f32 {
        // smooth, with a bright edge, a dark corner and a value half float cannot hold exactly
        let v = 0.004 + 0.9 * (x as f32 / 600.0) * (0.3 + 0.7 * y as f32 / 400.0);
        if x > 300 && y < 100 { v * 0.37 + 1.0 / 3.0 } else { v }
    }

    #[test]
    fn a_packed_file_has_the_raw_plane_as_half_float_tiles_and_the_samples_to_half_precision() {
        let (w, h) = (600, 400);
        let (file, _) = float_dng(w, h, 64, scene);
        let packed = pack_bytes(&file).unwrap();
        let (pw, ph, plane) = read_packed(&packed).expect("a packed raw plane");
        assert_eq!((pw, ph), (w, h));
        for y in 0..h {
            for x in 0..w {
                let want = half::f16::from_f32(scene(x, y)).to_f32();
                assert_eq!(plane[y * w + x], want, "sample ({x}, {y})");
            }
        }
        // the tile tags say what the reader needs
        let tags = tag_map(&packed).unwrap();
        assert_eq!(tags["0/330.0#258"], 16u16.to_le_bytes());
        assert_eq!(tags["0/330.0#259"], 8u16.to_le_bytes());
        assert_eq!(tags["0/330.0#317"], 3u16.to_le_bytes());
        assert_eq!(tags["0/330.0#322"], (TILE as u32).to_le_bytes());
        assert_eq!(tags["0/330.0#323"], (TILE as u32).to_le_bytes());
        assert!(!tags.contains_key("0/330.0#278"), "no rows per strip left");
    }

    #[test]
    fn nothing_else_in_the_file_changes() {
        let (file, preview_strip) = float_dng(300, 200, 50, scene);
        let packed = pack_bytes(&file).unwrap();
        let (before, after) = (tag_map(&file).unwrap(), tag_map(&packed).unwrap());
        for (k, v) in &before {
            if k.starts_with("0/330.0#") && ["258", "259", "278"].iter().any(|t| k.ends_with(&format!("#{t}"))) {
                continue;
            }
            assert_eq!(after.get(k), Some(v), "{k} is as it was");
        }
        assert_eq!(after.keys().filter(|k| !before.contains_key(*k)).cloned().collect::<Vec<_>>(), ["0/330.0#317", "0/330.0#322", "0/330.0#323"]);
        // the preview's strip is where its offset says, byte for byte
        let w = Writer { src: &packed, out: Vec::new(), packed: false };
        let root = w.read_entries(u32_at(&packed, 4).unwrap() as usize).unwrap();
        let subs = numbers(root.iter().find(|e| e.tag == T_SUB_IFDS).unwrap());
        let prev = w.read_entries(subs[1] as usize).unwrap();
        let off = numbers(prev.iter().find(|e| e.tag == T_STRIP_OFFSETS).unwrap())[0] as usize;
        assert_eq!(&packed[off..off + preview_strip.len()], &preview_strip[..]);
    }

    #[test]
    fn it_is_smaller_and_a_packed_file_is_not_packed_again() {
        let (file, _) = float_dng(600, 400, 64, scene);
        let packed = pack_bytes(&file).unwrap();
        assert!(packed.len() * 3 < file.len(), "{} against {}", packed.len(), file.len());
        assert!(pack_bytes(&packed).unwrap_err().contains("already packed"));
        assert!(pack_bytes(b"not a tiff at all").is_err());
        // an 8-bit picture has no float plane to pack
        let mut b = Build::new();
        let ifd = b.ifd(vec![number_entry(T_WIDTH, LONG, &[4]), number_entry(T_LENGTH, LONG, &[4]), number_entry(T_BITS, SHORT, &[8]), number_entry(T_COMPRESSION, SHORT, &[1])]);
        b.out[4..8].copy_from_slice(&ifd.to_le_bytes());
        assert!(pack_bytes(&b.out).is_err());
    }

    /// The real thing, by hand: a merged DNG from the app packed, then read back by rawler (what Develop uses).
    /// `STORYLIGHT_PACK_DNG=<merged.dng> cargo test -p storylight-pipeline --lib a_real_merge -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a merged DNG in STORYLIGHT_PACK_DNG"]
    fn a_real_merge_packs_and_rawler_reads_it_back_within_half_float_precision() {
        let Some(path) = std::env::var_os("STORYLIGHT_PACK_DNG") else {
            eprintln!("STORYLIGHT_PACK_DNG is not set");
            return;
        };
        let src = std::path::PathBuf::from(path);
        let dst = std::env::temp_dir().join(format!("sl-pack-{}.dng", std::process::id()));
        let t = std::time::Instant::now();
        let packed = pack_file(&src, &dst).expect("packs");
        eprintln!("PACK {} -> {} bytes ({:.0}%) in {:.2} s", packed.before, packed.after, 100.0 * packed.after as f64 / packed.before as f64, t.elapsed().as_secs_f64());
        let (a, b) = (rawler::decode_file(&src).expect("the original reads"), rawler::decode_file(&dst).expect("rawler reads the packed file"));
        assert_eq!((a.width, a.height, a.cpp), (b.width, b.height, b.cpp));
        let (rawler::RawImageData::Float(x), rawler::RawImageData::Float(y)) = (&a.data, &b.data) else { panic!("float rasters") };
        let (mut worst, mut sum, mut n) = (0f64, 0f64, 0usize);
        for (u, v) in x.iter().zip(y.iter()) {
            if *u > 1e-4 {
                let rel = ((*u - *v) / *u).abs() as f64;
                worst = worst.max(rel);
                sum += rel;
                n += 1;
            }
        }
        eprintln!("READBACK {} samples over 1e-4: worst relative error {worst:.2e}, mean {:.2e}", n, sum / n.max(1) as f64);
        assert!(worst < 1e-3, "half float is 11 bits: {worst}");
        assert_eq!(a.whitelevel.0, b.whitelevel.0);
        assert_eq!(a.blacklevel.levels.len(), b.blacklevel.levels.len());
        let _ = std::fs::remove_file(&dst);
    }

    #[test]
    fn a_plane_that_is_not_a_whole_number_of_tiles_keeps_its_edges() {
        let (w, h) = (257, 259); // one more than a tile each way
        let (file, _) = float_dng(w, h, 17, |x, y| 0.001 * (x + 3 * y) as f32);
        let (_, _, plane) = read_packed(&pack_bytes(&file).unwrap()).unwrap();
        assert_eq!(plane[(h - 1) * w + w - 1], half::f16::from_f32(0.001 * (w - 1 + 3 * (h - 1)) as f32).to_f32());
        assert_eq!(plane[w - 1], half::f16::from_f32(0.001 * (w - 1) as f32).to_f32());
    }
}

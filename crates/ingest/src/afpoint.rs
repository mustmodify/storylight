//! Where the camera focused (#162): the AF point of a Canon CR3, read from the maker notes in the file's header.
//!
//! A CR3 is an ISO-BMFF file: `moov` holds a `uuid` box (Canon's) that holds the camera's TIFF blocks, `CMT1` (the main
//! IFD, orientation) and `CMT3` (the Canon maker notes). Tag 0x26 of the maker notes is `AFInfo2` (the R-series):
//!
//! ```text
//! [0] size  [1] area mode  [2] N points  [3] valid points  [4,5] image w,h  [6,7] AF image w,h
//! then N each of: widths, heights, X positions, Y positions (signed, from the centre of the AF image: X to the right,
//! Y UP), then ceil(N/16) 16-bit words of AFPointsInFocus and as many of AFPointsSelected (bit j = point j).
//! ```
//!
//! The positions are in the sensor's orientation, so they are turned by the file's orientation to the upright frame the
//! rest of the app speaks (fractions 0..1, 0,0 top left). Checked by eye on 300 R5 frames (portrait and landscape):
//! the points land on the face or the subject the camera focused. Only CR3 is read; any other file, or a CR3 whose
//! maker notes carry no AF record, gives `None` (and the caller falls back to something else).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The uuid of Canon's box inside `moov` (85c0b687-820f-11e0-8111-f4ce462b6a48).
const CANON_UUID: [u8; 16] = [0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48];

/// The most any one box here may be: the maker-note blocks are a few tens of KB.
const MAX_BOX: u64 = 4 << 20;

/// The AF point of the CR3 at `path`, as (x, y) fractions of the upright frame: the middle of the points the camera says
/// are in focus, else of the ones it selected. `None` for a file that is not a CR3, has no AF record, or says nothing.
pub fn af_point(path: &Path) -> Option<(f32, f32)> {
    if !path.extension()?.to_str()?.eq_ignore_ascii_case("cr3") {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    let (cmt1, cmt3) = canon_blocks(&mut f)?;
    let orientation = cmt1.as_deref().and_then(orientation_of_tiff).unwrap_or(1);
    af_point_of(&cmt3, orientation)
}

/// The AF point from the maker-note TIFF block and the frame's EXIF orientation (1-8).
pub fn af_point_of(maker_notes: &[u8], orientation: u16) -> Option<(f32, f32)> {
    let info = tiff_tag_i16(maker_notes, 0x26)?;
    let n = *info.get(2)? as usize;
    let (aw, ah) = (*info.get(6)? as f32, *info.get(7)? as f32);
    if n == 0 || n > 4096 || aw <= 0.0 || ah <= 0.0 {
        return None;
    }
    let words = n.div_ceil(16);
    let at = |block: usize| 8 + block * n;
    let masks = 8 + 4 * n;
    if info.len() < masks + 2 * words {
        return None;
    }
    let bit = |first: usize, j: usize| (info[first + j / 16] as u16 >> (j % 16)) & 1 == 1;
    let mut chosen: Vec<usize> = (0..n).filter(|&j| bit(masks, j)).collect();
    if chosen.is_empty() {
        chosen = (0..n).filter(|&j| bit(masks + words, j)).collect();
    }
    if chosen.is_empty() {
        return None;
    }
    let mean = |block: usize| chosen.iter().map(|&j| info[at(block) + j] as f32).sum::<f32>() / chosen.len() as f32;
    let (u, v) = (0.5 + mean(2) / aw, 0.5 - mean(3) / ah);
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    // Sensor fractions to the upright frame, by EXIF orientation.
    let (x, y) = match orientation {
        2 => (1.0 - u, v),
        3 => (1.0 - u, 1.0 - v),
        4 => (u, 1.0 - v),
        5 => (v, u),
        6 => (1.0 - v, u),
        7 => (1.0 - v, 1.0 - u),
        8 => (v, 1.0 - u),
        _ => (u, v),
    };
    Some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
}

/// Walk the boxes of `r` from the start to `moov`, into Canon's uuid box, and return `CMT1` (if any) and `CMT3`.
fn canon_blocks(r: &mut (impl Read + Seek)) -> Option<(Option<Vec<u8>>, Vec<u8>)> {
    let len = r.seek(SeekFrom::End(0)).ok()?;
    let mut pos = 0u64;
    while pos + 8 <= len {
        let (kind, start, end) = box_at(r, pos, len)?;
        if &kind == b"moov" {
            return canon_in_moov(r, start, end);
        }
        pos = end;
    }
    None
}

fn canon_in_moov(r: &mut (impl Read + Seek), start: u64, end: u64) -> Option<(Option<Vec<u8>>, Vec<u8>)> {
    let mut pos = start;
    while pos + 8 <= end {
        let (kind, body, next) = box_at(r, pos, end)?;
        if &kind == b"uuid" && next - body >= 16 {
            r.seek(SeekFrom::Start(body)).ok()?;
            let mut id = [0u8; 16];
            r.read_exact(&mut id).ok()?;
            if id == CANON_UUID {
                let (mut cmt1, mut cmt3) = (None, None);
                let mut q = body + 16;
                while q + 8 <= next {
                    let (k, s, e) = box_at(r, q, next)?;
                    let want = match &k {
                        b"CMT1" => Some(&mut cmt1),
                        b"CMT3" => Some(&mut cmt3),
                        _ => None,
                    };
                    if let Some(slot) = want {
                        if e - s <= MAX_BOX {
                            r.seek(SeekFrom::Start(s)).ok()?;
                            let mut b = vec![0u8; (e - s) as usize];
                            r.read_exact(&mut b).ok()?;
                            *slot = Some(b);
                        }
                    }
                    q = e;
                }
                return Some((cmt1, cmt3?));
            }
        }
        pos = next;
    }
    None
}

/// The box at `pos` inside a container ending at `limit`: (type, start of its body, end of the box).
fn box_at(r: &mut (impl Read + Seek), pos: u64, limit: u64) -> Option<([u8; 4], u64, u64)> {
    r.seek(SeekFrom::Start(pos)).ok()?;
    let mut h = [0u8; 8];
    r.read_exact(&mut h).ok()?;
    let size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
    let kind = [h[4], h[5], h[6], h[7]];
    let (head, total) = match size {
        0 => (8, limit - pos),
        1 => {
            let mut big = [0u8; 8];
            r.read_exact(&mut big).ok()?;
            (16, u64::from_be_bytes(big))
        }
        n => (8, n),
    };
    (total >= head && pos + total <= limit).then_some((kind, pos + head, pos + total))
}

fn endian(t: &[u8]) -> Option<bool> {
    match t.get(..2)? {
        b"II" => Some(true),
        b"MM" => Some(false),
        _ => None,
    }
}

fn rd16(t: &[u8], at: usize, le: bool) -> Option<u16> {
    let b: [u8; 2] = t.get(at..at + 2)?.try_into().ok()?;
    Some(if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
}

fn rd32(t: &[u8], at: usize, le: bool) -> Option<u32> {
    let b: [u8; 4] = t.get(at..at + 4)?.try_into().ok()?;
    Some(if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
}

/// The entry of `tag` in a TIFF block's first IFD: (type, count, the bytes of its value).
fn tiff_entry(t: &[u8], tag: u16) -> Option<(u16, usize, &[u8])> {
    let le = endian(t)?;
    let ifd = rd32(t, 4, le)? as usize;
    let n = rd16(t, ifd, le)? as usize;
    for i in 0..n {
        let e = ifd + 2 + i * 12;
        if rd16(t, e, le)? != tag {
            continue;
        }
        let (ty, count) = (rd16(t, e + 2, le)?, rd32(t, e + 4, le)? as usize);
        let width = match ty {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        let size = count.checked_mul(width)?;
        let at = if size <= 4 { e + 8 } else { rd32(t, e + 8, le)? as usize };
        return Some((ty, count, t.get(at..at.checked_add(size)?)?));
    }
    None
}

/// A tag of 16-bit values, read as signed.
fn tiff_tag_i16(t: &[u8], tag: u16) -> Option<Vec<i16>> {
    let le = endian(t)?;
    let (ty, count, raw) = tiff_entry(t, tag)?;
    if ty != 3 && ty != 8 {
        return None;
    }
    (0..count).map(|i| rd16(raw, i * 2, le).map(|v| v as i16)).collect()
}

fn orientation_of_tiff(t: &[u8]) -> Option<u16> {
    let le = endian(t)?;
    let (ty, count, raw) = tiff_entry(t, 0x112)?;
    (ty == 3 && count >= 1).then(|| rd16(raw, 0, le)).flatten()
}

/// Synthetic CR3-shaped files for tests, here and in the app (a real one is 50 MB). Not used by the app itself.
#[doc(hidden)]
pub mod fixture {
    use super::CANON_UUID;

    /// A little-endian TIFF block with the given SHORT-array tags.
    pub fn tiff(tags: &[(u16, Vec<i16>)]) -> Vec<u8> {
        let n = tags.len();
        let mut data_at = 8 + 2 + n * 12 + 4;
        let mut ifd = Vec::new();
        let mut data = Vec::new();
        for (tag, vals) in tags {
            ifd.extend(tag.to_le_bytes());
            ifd.extend(3u16.to_le_bytes());
            ifd.extend((vals.len() as u32).to_le_bytes());
            let raw: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
            if raw.len() <= 4 {
                let mut four = raw.clone();
                four.resize(4, 0);
                ifd.extend(four);
            } else {
                ifd.extend((data_at as u32).to_le_bytes());
                data_at += raw.len();
                data.extend(raw);
            }
        }
        let mut t = b"II*\0".to_vec();
        t.extend(8u32.to_le_bytes());
        t.extend((n as u16).to_le_bytes());
        t.extend(ifd);
        t.extend(0u32.to_le_bytes());
        t.extend(data);
        t
    }

    /// An AFInfo2 record: a grid of `cols` x `rows` points centred at (0, 0), 204 apart, of which `in_focus` are in focus.
    pub fn af_info(cols: usize, rows: usize, in_focus: &[usize], selected: &[usize]) -> Vec<i16> {
        let n = cols * rows;
        let words = n.div_ceil(16);
        let mut v = vec![0i16; 8];
        v[2] = n as i16;
        v[3] = n as i16;
        v[6] = 8192;
        v[7] = 5464;
        v.extend(std::iter::repeat(184).take(n));
        v.extend(std::iter::repeat(180).take(n));
        for j in 0..n {
            v.push(((j % cols) as i32 * 204 - (cols as i32 - 1) * 102) as i16);
        }
        for j in 0..n {
            v.push((-(((j / cols) as i32) * 200 - (rows as i32 - 1) * 100)) as i16); // the first row is the top: Y up
        }
        for set in [in_focus, selected] {
            let mut m = vec![0u16; words];
            for &j in set {
                m[j / 16] |= 1 << (j % 16);
            }
            v.extend(m.into_iter().map(|w| w as i16));
        }
        v
    }

    fn mk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(body);
        b
    }

    /// A CR3-shaped file: ftyp, moov(uuid(CMT1, CMT3)), mdat.
    pub fn cr3(orientation: u16, af: Option<Vec<i16>>) -> Vec<u8> {
        let cmt1 = tiff(&[(0x112, vec![orientation as i16])]);
        let cmt3 = tiff(&af.map(|a| vec![(0x26u16, a)]).unwrap_or_default());
        let mut canon = CANON_UUID.to_vec();
        canon.extend(mk(b"CMT1", &cmt1));
        canon.extend(mk(b"CMT3", &cmt3));
        let mut out = mk(b"ftyp", b"crx \0\0\0\x01crx isom");
        out.extend(mk(b"moov", &mk(b"uuid", &canon)));
        out.extend(mk(b"mdat", &[0u8; 64]));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::*;
    use super::*;

    fn read(bytes: &[u8]) -> Option<(f32, f32)> {
        let dir = std::env::temp_dir().join(format!("sl-afpoint-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // one name per call: two tests whose fixtures have the same length and byte sum used to share a file, and one deleted it under the other
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let p = dir.join(format!("f{}.CR3", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::write(&p, bytes).unwrap();
        let r = af_point(&p);
        let _ = std::fs::remove_file(&p);
        r
    }

    fn near(a: Option<(f32, f32)>, x: f32, y: f32) -> bool {
        a.is_some_and(|(ax, ay)| (ax - x).abs() < 0.01 && (ay - y).abs() < 0.01)
    }

    #[test]
    fn the_point_in_focus_is_read_from_a_cr3s_maker_notes() {
        // A 9 x 9 grid: point 40 is the middle (0, 0) = the centre of the frame.
        assert!(near(read(&cr3(1, Some(af_info(9, 9, &[40], &[])))), 0.5, 0.5));
        // Point 0 is the top-left corner of the grid: left of centre by 4 x 204 of 8192, above it by 4 x 200 of 5464.
        let p = read(&cr3(1, Some(af_info(9, 9, &[0], &[]))));
        assert!(near(p, 0.5 - 816.0 / 8192.0, 0.5 - 800.0 / 5464.0), "{p:?}");
        // Several points in focus: their middle.
        assert!(near(read(&cr3(1, Some(af_info(9, 9, &[0, 8], &[])))), 0.5, 0.5 - 800.0 / 5464.0));
    }

    #[test]
    fn selected_points_stand_in_when_none_is_in_focus_and_nothing_chosen_is_nothing() {
        assert!(near(read(&cr3(1, Some(af_info(9, 9, &[], &[40])))), 0.5, 0.5));
        assert_eq!(read(&cr3(1, Some(af_info(9, 9, &[], &[])))), None);
    }

    #[test]
    fn the_point_is_turned_with_the_frame() {
        // The same point (top-left of the grid) in a frame shot upright, turned a quarter each way, and upside down.
        let af = af_info(9, 9, &[0], &[]);
        let (u, v) = (0.5 - 816.0 / 8192.0, 0.5 - 800.0 / 5464.0);
        assert!(near(read(&cr3(3, Some(af.clone()))), 1.0 - u, 1.0 - v));
        assert!(near(read(&cr3(6, Some(af.clone()))), 1.0 - v, u));
        assert!(near(read(&cr3(8, Some(af))), v, 1.0 - u));
    }

    #[test]
    fn a_file_with_no_af_record_or_that_is_not_a_cr3_has_no_point() {
        assert_eq!(read(&cr3(1, None)), None, "maker notes without AFInfo2");
        assert_eq!(read(b"not a raw file at all"), None);
        let dir = std::env::temp_dir().join(format!("sl-afpoint-other-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let jpg = dir.join("a.jpg");
        std::fs::write(&jpg, cr3(1, Some(af_info(9, 9, &[40], &[])))).unwrap();
        assert_eq!(af_point(&jpg), None, "only CR3 is read");
        assert_eq!(af_point(&dir.join("missing.CR3")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_record_is_none_not_a_panic() {
        let mut short = af_info(9, 9, &[40], &[]);
        short.truncate(100);
        assert_eq!(read(&cr3(1, Some(short))), None, "the masks run off the end");
        let mut zero = af_info(9, 9, &[40], &[]);
        zero[2] = 0;
        assert_eq!(af_point_of(&tiff(&[(0x26, zero)]), 1), None, "no points");
        let mut wide = af_info(9, 9, &[0], &[]);
        wide[6] = 100; // an AF image far smaller than the offsets: the point falls outside the frame
        assert_eq!(af_point_of(&tiff(&[(0x26, wide)]), 1), None);
    }
}

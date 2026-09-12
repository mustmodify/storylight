//! The quick check of a freshly staged copy: its size and its header.
//!
//! Run on the temp file before it is published (see `import_group`), so a copy
//! that was cut short, or whose first bytes are not a photo's, never reaches the
//! real name; unless the card's own file fails the same header rule in the same
//! way, when the copy is faithful and `import_group` publishes it and warns. It
//! reads a few small pieces of the file and never the whole of it.
//! It rejects only what is certainly broken (the wrong signature, a zeroed
//! header, a box, the first IFD or a segment that points past the end of the
//! file); a file it cannot judge is accepted, because refusing a valid photo is
//! worse than missing a damaged one. In a TIFF-based raw only the header and the
//! first IFD can fail it: a later pointer or table that leaves the file ends the
//! walk, accepted, because some readers tolerate that and a cut-short copy is
//! already the size check's. The full byte-for-byte check is `verify_copies`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Boxes, IFDs or marker segments one walk follows before it stops and accepts
/// the rest.
const WALK_CAP: usize = 256;

/// Why [`check_copy`] refused a staged copy, as a sentence (its `Display`).
#[derive(Debug, PartialEq, Eq)]
pub enum CopyFault {
    /// The copy could not be read, or is not the original's length: damaged
    /// whatever the original holds.
    Size(String),
    /// The copy has the right length and does not begin the way a file of its
    /// extension does. If the original fails the same way ([`check_header`]),
    /// the copy is faithful to a broken file.
    Header(String),
}

impl std::fmt::Display for CopyFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Size(why) | Self::Header(why)) = self;
        f.write_str(why)
    }
}

/// Is the staged copy at `tmp` `expected_len` bytes long, and does it begin the
/// way a file of extension `ext` does? The fault, when not.
pub fn check_copy(tmp: &Path, expected_len: u64, ext: &str) -> Result<(), CopyFault> {
    let mut f = File::open(tmp).map_err(|e| CopyFault::Size(format!("cannot open the copy to check it ({e})")))?;
    let len = f.metadata().map_err(|e| CopyFault::Size(format!("cannot read the copy's size ({e})")))?.len();
    if len != expected_len {
        return Err(CopyFault::Size(format!("the copy is {len} bytes but the original is {expected_len}")));
    }
    check_header_in(&mut f, len, ext).map_err(CopyFault::Header)
}

/// The header rules for `ext` on the file at `path`, whatever its length. Opens
/// it read-only; this is how the card's own file is asked whether it fails as
/// its copy did. The reason, when it does: the reason text is the same for the
/// same bytes, so a faithful copy of a broken file gives the very same one.
pub fn check_header(path: &Path, ext: &str) -> Result<(), String> {
    let mut f = File::open(path).map_err(|e| format!("cannot open the file to check it ({e})"))?;
    let len = f.metadata().map_err(|e| format!("cannot read the file's size ({e})"))?.len();
    check_header_in(&mut f, len, ext)
}

/// The header rules for `ext`, on a file `len` bytes long.
pub(crate) fn check_header_in<R: Read + Seek>(r: &mut R, len: u64, ext: &str) -> Result<(), String> {
    let ext = ext.to_ascii_lowercase();
    let mut p = Probe { r, len };
    let checked = match ext.as_str() {
        "cr3" | "mp4" | "mov" => check_bmff(&mut p, &ext),
        "cr2" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "srw" | "dng" | "pef" | "tif" | "tiff" | "3fr" | "iiq" | "orf" | "rw2" => {
            check_tiff(&mut p, &ext)
        }
        "raf" => check_signature(&mut p, b"FUJIFILMCCD-RAW ", 0),
        "jpg" | "jpeg" => check_jpeg(&mut p),
        "png" => check_png(&mut p),
        "avi" => check_avi(&mut p),
        _ => Ok(()),
    };
    checked.map_err(|e| format!("the header is not a valid .{}: {e}", ext.to_uppercase()))
}

/// Small reads at chosen offsets of a file `len` bytes long.
struct Probe<'a, R> {
    r: &'a mut R,
    len: u64,
}

impl<R: Read + Seek> Probe<'_, R> {
    /// The `N` bytes at `off`; an error when the file ends before them.
    fn at<const N: usize>(&mut self, off: u64) -> Result<[u8; N], String> {
        if off.saturating_add(N as u64) > self.len {
            return Err(format!("the file ends at {} bytes, before offset {}", self.len, off.saturating_add(N as u64)));
        }
        let mut b = [0u8; N];
        self.r
            .seek(SeekFrom::Start(off))
            .and_then(|_| self.r.read_exact(&mut b))
            .map_err(|e| format!("cannot read at offset {off} ({e})"))?;
        Ok(b)
    }
}

fn check_signature<R: Read + Seek, const N: usize>(p: &mut Probe<R>, sig: &[u8; N], at: u64) -> Result<(), String> {
    if &p.at::<N>(at)? == sig {
        Ok(())
    } else {
        Err(format!("it does not begin with {}", String::from_utf8_lossy(sig).trim_end()))
    }
}

/// CR3, MP4, MOV: the top-level boxes, from the start to the first mdat, each
/// inside the file by its size field; a CR3 also has a moov. A CR3 must begin
/// with ftyp; a movie may begin with any box whose 4-byte type is printable
/// ASCII (ftyp, wide, free, uuid, junk, ...), so a zeroed or garbage header is
/// refused and a box that only looks unusual is not.
fn check_bmff<R: Read + Seek>(p: &mut Probe<R>, ext: &str) -> Result<(), String> {
    let (mut pos, mut moov) = (0u64, false);
    for n in 0..WALK_CAP {
        if n > 0 && pos + 8 > p.len {
            break; // nothing but padding left
        }
        let h = p.at::<8>(pos)?;
        let kind = [h[4], h[5], h[6], h[7]];
        let name = String::from_utf8_lossy(&kind).into_owned();
        if n == 0 {
            if ext == "cr3" && &kind != b"ftyp" {
                return Err(format!("the first box is '{name}', not ftyp"));
            }
            if !kind.iter().all(|b| (0x20..=0x7E).contains(b)) {
                return Err(format!("the first box has the type {kind:02X?}, which is not text"));
            }
        }
        let size = match u32::from_be_bytes([h[0], h[1], h[2], h[3]]) {
            0 => p.len - pos, // to the end of the file
            1 => {
                let big = u64::from_be_bytes(p.at::<8>(pos + 8)?);
                if big < 16 {
                    return Err(format!("the '{name}' box at {pos} claims {big} bytes, less than its own header"));
                }
                big
            }
            s if s < 8 => return Err(format!("the '{name}' box at {pos} claims {s} bytes, less than its own header")),
            s => u64::from(s),
        };
        if size > p.len - pos {
            return Err(format!("the '{name}' box at {pos} claims {size} bytes but only {} are left", p.len - pos));
        }
        moov |= &kind == b"moov";
        if &kind == b"mdat" && (ext != "cr3" || moov) {
            return Ok(());
        }
        pos += size;
    }
    if ext == "cr3" && !moov && pos + 8 > p.len {
        return Err("it has no moov box".to_string());
    }
    Ok(())
}

/// The TIFF-based raws and tif/tiff: byte-order mark, the format's magic, then
/// the first IFD, whose offset and entry table must be inside the file. The
/// walk goes on along the chain, but only to stop: a later pointer or table
/// that leaves the file ends it, accepted (a chain that loops back is refused).
fn check_tiff<R: Read + Seek>(p: &mut Probe<R>, ext: &str) -> Result<(), String> {
    let h = p.at::<8>(0)?;
    let le = match &h[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return Err("it has no byte-order mark (II or MM)".to_string()),
    };
    let rd16 = |b: [u8; 2]| u64::from(if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) });
    let rd32 = |b: [u8; 4]| u64::from(if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) });
    let magic = rd16([h[2], h[3]]);
    let magic_ok = match ext {
        // Headers this check cannot vouch for beyond the byte-order mark.
        "3fr" | "iiq" => return Ok(()),
        "orf" => magic == 0x4F52 || magic == 0x5352,
        "rw2" => magic == 0x55,
        "tif" | "tiff" => magic == 42 || magic == 43,
        _ => magic == 42,
    };
    if !magic_ok {
        return Err(format!("its magic number is {magic}"));
    }
    if magic == 43 {
        return Ok(()); // BigTIFF: header only
    }
    let mut ifd = rd32([h[4], h[5], h[6], h[7]]);
    let mut seen = Vec::new();
    for n in 0..WALK_CAP {
        // Only the first IFD can fail the file for leaving it; after that the walk just ends.
        let outside = |why: String| if n == 0 { Err(why) } else { Ok(()) };
        if ifd < 8 || ifd + 2 > p.len {
            return outside(format!("an IFD offset ({ifd}) is outside the file"));
        }
        if seen.contains(&ifd) {
            return Err(format!("the IFD chain loops back to {ifd}"));
        }
        seen.push(ifd);
        if ext == "rw2" {
            return Ok(()); // the first IFD is where the header says; its layout is not walked
        }
        let entries = rd16(p.at::<2>(ifd)?);
        let end = ifd + 2 + entries * 12;
        if end > p.len {
            return outside(format!("the IFD at {ifd} has {entries} entries, which run past the end of the file"));
        }
        if end + 4 > p.len {
            return Ok(()); // no next pointer written
        }
        ifd = rd32(p.at::<4>(end)?);
        if ifd == 0 {
            return Ok(());
        }
    }
    Ok(())
}

/// Starts FF D8 FF, and the marker segments up to the scan keep their lengths
/// inside the file. The end of the image is not looked for.
fn check_jpeg<R: Read + Seek>(p: &mut Probe<R>) -> Result<(), String> {
    if p.at::<3>(0)? != [0xFF, 0xD8, 0xFF] {
        return Err("it does not begin FF D8 FF".to_string());
    }
    let mut pos = 2u64;
    for _ in 0..WALK_CAP {
        let m = p.at::<2>(pos)?;
        if m[0] != 0xFF {
            return Ok(()); // not a marker: some writers pad here, so stop looking
        }
        match m[1] {
            0xFF => pos += 1,                          // fill before a marker
            0x00 => return Ok(()),                     // byte stuffing, not a marker
            0x01 | 0xD0..=0xD8 => pos += 2,            // markers with no length
            0xD9 => return Ok(()),
            marker => {
                let l = u64::from(u16::from_be_bytes(p.at::<2>(pos + 2)?));
                if l < 2 {
                    return Err(format!("the segment at {pos} has a length of {l}"));
                }
                if pos + 2 + l > p.len {
                    return Err(format!("the segment at {pos} claims {l} bytes and runs past the end of the file"));
                }
                if marker == 0xDA {
                    return Ok(()); // the scan: picture data follows
                }
                pos += 2 + l;
            }
        }
    }
    Ok(())
}

/// The 8-byte signature, then an IHDR chunk of length 13 (with its checksum).
fn check_png<R: Read + Seek>(p: &mut Probe<R>) -> Result<(), String> {
    if p.at::<8>(0)? != [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return Err("it does not begin with the PNG signature".to_string());
    }
    let c = p.at::<8>(8)?;
    if &c[4..] != b"IHDR" || u32::from_be_bytes([c[0], c[1], c[2], c[3]]) != 13 {
        return Err("the first chunk is not a 13-byte IHDR".to_string());
    }
    p.at::<4>(8 + 8 + 13).map(|_| ())
}

/// `RIFF`, a size, `AVI `.
fn check_avi<R: Read + Seek>(p: &mut Probe<R>) -> Result<(), String> {
    let h = p.at::<12>(0)?;
    if &h[..4] == b"RIFF" && &h[8..] == b"AVI " {
        Ok(())
    } else {
        Err("it is not a RIFF AVI file".to_string())
    }
}

#[cfg(test)]
pub(crate) mod sample {
    //! Small valid files, and the pieces to build damaged ones.

    /// `body` in an ISO-BMFF box of `kind`.
    pub fn bmff_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    /// The 8-byte TIFF header.
    pub fn tiff_header(le: bool, magic: u16, first_ifd: u32) -> Vec<u8> {
        let mut v = if le { b"II".to_vec() } else { b"MM".to_vec() };
        let (m, o) = if le { (magic.to_le_bytes(), first_ifd.to_le_bytes()) } else { (magic.to_be_bytes(), first_ifd.to_be_bytes()) };
        v.extend_from_slice(&m);
        v.extend_from_slice(&o);
        v
    }

    /// An IFD of `entries` empty 12-byte entries followed by the offset of the
    /// next IFD.
    pub fn tiff_ifd(le: bool, entries: u16, next: u32) -> Vec<u8> {
        let mut v = if le { entries.to_le_bytes() } else { entries.to_be_bytes() }.to_vec();
        v.extend(std::iter::repeat(0u8).take(entries as usize * 12));
        v.extend_from_slice(&if le { next.to_le_bytes() } else { next.to_be_bytes() });
        v
    }

    /// A JPEG marker segment: `FF marker`, the length, `body`.
    pub fn jpeg_segment(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, marker];
        v.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        v.extend_from_slice(body);
        v
    }

    pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    /// A PNG chunk (its checksum left zero: the check does not read it).
    pub fn png_chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = (body.len() as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v.extend_from_slice(&[0; 4]);
        v
    }

    /// A minimal valid file of the class `ext` belongs to, with `payload` as its
    /// picture data (the part after the header). An extension with no header
    /// rule gets the payload alone.
    pub fn file(ext: &str, payload: &[u8]) -> Vec<u8> {
        match ext.to_ascii_lowercase().as_str() {
            "cr3" | "mp4" | "mov" => [
                bmff_box(b"ftyp", b"crx \0\0\0\x01crx isom"),
                bmff_box(b"moov", b""),
                bmff_box(b"mdat", payload),
            ]
            .concat(),
            "orf" => [tiff_header(true, 0x4F52, 8), tiff_ifd(true, 1, 0), payload.to_vec()].concat(),
            "rw2" => [tiff_header(true, 0x55, 8), tiff_ifd(true, 1, 0), payload.to_vec()].concat(),
            "cr2" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "srw" | "dng" | "pef" | "tif" | "tiff" | "3fr" | "iiq" => {
                [tiff_header(true, 42, 8), tiff_ifd(true, 1, 0), payload.to_vec()].concat()
            }
            "raf" => [b"FUJIFILMCCD-RAW ".to_vec(), payload.to_vec()].concat(),
            "jpg" | "jpeg" => [
                vec![0xFF, 0xD8],
                jpeg_segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"),
                jpeg_segment(0xDA, &[1, 1, 0, 0, 0x3F, 0]),
                payload.to_vec(),
            ]
            .concat(),
            "png" => [PNG_SIGNATURE.to_vec(), png_chunk(b"IHDR", &[0; 13]), payload.to_vec()].concat(),
            "avi" => [b"RIFF".to_vec(), (payload.len() as u32 + 4).to_le_bytes().to_vec(), b"AVI ".to_vec(), payload.to_vec()].concat(),
            _ => payload.to_vec(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::sample::*;
    use super::*;
    use std::fs;
    use std::io::Cursor;

    /// Every extension that has a header rule.
    const CLASSES: &[&str] = &[
        "cr3", "mp4", "mov", "cr2", "nef", "nrw", "arw", "srf", "sr2", "srw", "dng", "pef", "tif", "tiff", "3fr", "iiq", "orf", "rw2",
        "raf", "jpg", "jpeg", "png", "avi",
    ];

    fn header(ext: &str, bytes: &[u8]) -> Result<(), String> {
        check_header_in(&mut Cursor::new(bytes), bytes.len() as u64, ext)
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sl-copycheck-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_valid_file_of_every_class_passes() {
        for ext in CLASSES {
            let f = file(ext, b"picture data");
            assert_eq!(header(ext, &f), Ok(()), ".{ext}");
            assert_eq!(header(&ext.to_uppercase(), &f), Ok(()), ".{} as the card spells it", ext.to_uppercase());
        }
        // Other valid shapes: big-endian TIFF, BigTIFF, a JPEG that ends in EOI.
        let be = [tiff_header(false, 42, 8), tiff_ifd(false, 3, 0), vec![1; 9]].concat();
        assert_eq!(header("nef", &be), Ok(()), "big-endian TIFF");
        assert_eq!(header("tif", &[tiff_header(true, 43, 8), vec![0; 40]].concat()), Ok(()), "BigTIFF");
        assert_eq!(header("orf", &[tiff_header(false, 0x4F52, 8), tiff_ifd(false, 1, 0)].concat()), Ok(()), "big-endian ORF");
        assert_eq!(header("orf", &[tiff_header(true, 0x5352, 8), tiff_ifd(true, 1, 0)].concat()), Ok(()), "ORF 'SR'");
        assert_eq!(header("3fr", &[tiff_header(true, 0x4949, 8), vec![0; 30]].concat()), Ok(()), "3fr: any magic");
        assert_eq!(header("jpg", &[file("jpg", b"scan"), vec![0xFF, 0xD9]].concat()), Ok(()), "JPEG with EOI");
        assert_eq!(header("xyz", b"anything at all"), Ok(()), "an extension with no rule: size only");
    }

    #[test]
    fn a_copy_of_the_wrong_length_fails_the_size_check() {
        let dir = scratch("size");
        let good = file("cr3", &[9u8; 5000]);
        let p = dir.join("IMG_0001.CR3.tmp.1.1");
        fs::write(&p, &good).unwrap();
        assert_eq!(check_copy(&p, good.len() as u64, "CR3"), Ok(()), "the right length passes");

        fs::write(&p, &good[..good.len() - 1]).unwrap();
        let fault = check_copy(&p, good.len() as u64, "cr3").unwrap_err();
        let e = fault.to_string();
        assert!(e.contains(&(good.len() - 1).to_string()) && e.contains(&good.len().to_string()), "names both lengths: {e}");
        assert!(matches!(fault, CopyFault::Size(_)), "a wrong length is a size fault: {fault:?}");
        fs::write(&p, b"").unwrap();
        assert!(check_copy(&p, good.len() as u64, "cr3").is_err(), "an empty copy");
        fs::write(&p, [good.clone(), vec![0]].concat()).unwrap();
        assert!(check_copy(&p, good.len() as u64, "cr3").is_err(), "a copy one byte too long");
        fs::write(&p, b"abc").unwrap();
        assert_eq!(check_copy(&p, 3, "xyz"), Ok(()));
        assert!(check_copy(&p, 4, "xyz").is_err(), "an extension with no header rule still has its size checked");
        assert!(check_copy(&dir.join("missing"), 3, "xyz").is_err(), "a copy that cannot be opened");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_wrong_header_is_a_header_fault_and_the_same_bytes_fail_the_same_way_anywhere() {
        let dir = scratch("fault");
        let whole = file("cr3", &[9u8; 500]);
        let cut = &whole[..whole.len() - 100]; // the mdat box claims more than the file holds
        let staged = dir.join("IMG_0001.CR3.tmp.1.1");
        fs::write(&staged, cut).unwrap();
        let fault = check_copy(&staged, cut.len() as u64, "cr3").unwrap_err();
        assert!(matches!(fault, CopyFault::Header(_)), "the right length, a wrong header: {fault:?}");

        // The card's own file, read where it is: the same bytes give the very same reason.
        let card = dir.join("IMG_0001.CR3");
        fs::write(&card, cut).unwrap();
        assert_eq!(check_header(&card, "CR3").unwrap_err(), fault.to_string());
        fs::write(&card, &whole).unwrap();
        assert_eq!(check_header(&card, "cr3"), Ok(()));
        assert!(check_header(&dir.join("missing"), "cr3").is_err(), "a file that cannot be opened");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_zeroed_or_overwritten_header_fails_each_class() {
        for ext in CLASSES {
            let f = file(ext, b"picture data");
            let mut zeroed = f.clone();
            zeroed[..16.min(f.len())].fill(0);
            assert!(header(ext, &zeroed).is_err(), ".{ext}: a zeroed header passes");
            assert!(header(ext, &vec![0xAA; f.len()]).is_err(), ".{ext}: garbage passes");
            assert!(header(ext, &[]).is_err(), ".{ext}: an empty file passes");
        }
    }

    #[test]
    fn box_sizes_are_followed_through_an_iso_bmff_file() {
        let ftyp = bmff_box(b"ftyp", b"crx \0\0\0\x01crx ");
        let moov = bmff_box(b"moov", b"");
        let mdat = bmff_box(b"mdat", &[1u8; 100]);
        let all = [ftyp.clone(), moov.clone(), mdat.clone()].concat();
        for ext in ["cr3", "mp4", "mov"] {
            assert_eq!(header(ext, &all), Ok(()), ".{ext}");
            assert!(header(ext, &all[..all.len() - 10]).is_err(), ".{ext}: the mdat box runs past the end of the file");
            let mut tiny = all.clone();
            tiny[ftyp.len()..ftyp.len() + 4].copy_from_slice(&5u32.to_be_bytes());
            assert!(header(ext, &tiny).is_err(), ".{ext}: a box smaller than its own header");
        }
        // A 64-bit size (size field 1), and a size of 0 (to the end of the file).
        let big = |largesize: u64| [ftyp.clone(), moov.clone(), vec![0, 0, 0, 1], b"mdat".to_vec(), largesize.to_be_bytes().to_vec(), vec![1; 50]].concat();
        assert_eq!(header("cr3", &big(66)), Ok(()), "64-bit box size");
        assert!(header("cr3", &big(6600)).is_err(), "a 64-bit size past the end");
        assert!(header("cr3", &big(9)).is_err(), "a 64-bit size under its own header");
        let to_end = [ftyp.clone(), moov.clone(), vec![0, 0, 0, 0], b"mdat".to_vec(), vec![1; 50]].concat();
        assert_eq!(header("cr3", &to_end), Ok(()), "a box that runs to the end of the file");
        // The first box: a CR3 begins with ftyp; a movie may begin with any box whose type is
        // text and whose size fits (wide, uuid, junk...), but not with a zeroed or garbage header.
        let wide = [bmff_box(b"wide", b""), moov.clone(), mdat.clone()].concat();
        assert!(header("cr3", &wide).is_err(), "a CR3 must begin with ftyp");
        assert_eq!(header("mov", &wide), Ok(()), "an old QuickTime movie may begin with wide");
        for first in [bmff_box(b"uuid", &[7u8; 16]), bmff_box(b"JUNK", b"x")] {
            for ext in ["mp4", "mov"] {
                assert_eq!(header(ext, &[first.clone(), moov.clone(), mdat.clone()].concat()), Ok(()), ".{ext}: a first box that is not in a list of seven");
            }
            assert!(header("cr3", &[first.clone(), ftyp.clone(), moov.clone(), mdat.clone()].concat()).is_err(), "a CR3 still begins with ftyp");
        }
        for kind in [[0u8; 4], [0xAA; 4], [b'u', 0, b'i', b'd'], [0xA9, b'x', b'y', b'z']] {
            let garbage = [bmff_box(&kind, &[1u8; 12]), mdat.clone()].concat();
            assert!(header("mp4", &garbage).is_err(), "a first box type of {kind:?} is not text");
        }
        let too_big = [vec![0, 0, 0, 200], b"uuid".to_vec(), vec![1; 20]].concat();
        assert!(header("mov", &too_big).is_err(), "a first box that claims more than the file holds");
        // A CR3 has a moov (even after the mdat); a movie need not.
        let no_moov = [ftyp.clone(), mdat.clone()].concat();
        assert!(header("cr3", &no_moov).is_err(), "a CR3 without moov");
        assert_eq!(header("mp4", &no_moov), Ok(()), "an mp4 without moov is not certainly broken");
        assert_eq!(header("cr3", &[ftyp.clone(), mdat.clone(), moov.clone()].concat()), Ok(()), "moov after mdat");
    }

    #[test]
    fn the_ifd_chain_is_followed_through_a_tiff_file() {
        let h = |first| tiff_header(true, 42, first);
        let ifd = |next| tiff_ifd(true, 2, next); // 2 + 24 + 4 = 30 bytes
        let tail = vec![5u8; 16];
        for ext in ["dng", "cr2", "nef", "arw", "tif"] {
            assert_eq!(header(ext, &[h(8), ifd(38), ifd(0), tail.clone()].concat()), Ok(()), ".{ext}: two IFDs");
            assert!(header(ext, &[h(10_000), ifd(0), tail.clone()].concat()).is_err(), ".{ext}: the first IFD is past the end");
            assert!(header(ext, &[h(0), ifd(0), tail.clone()].concat()).is_err(), ".{ext}: no first IFD");
            assert!(header(ext, &[h(8), vec![0xFF, 0xFF], vec![0; 40]].concat()).is_err(), ".{ext}: the first entry table runs past the end");
            // Only the first IFD and the header decide; once a later pointer or table is out of range the walk
            // stops and the file is accepted (a cut-short copy is the size check's, a cut-short source the card's).
            assert_eq!(header(ext, &[h(8), ifd(99_999), tail.clone()].concat()), Ok(()), ".{ext}: the next IFD is past the end");
            assert_eq!(header(ext, &[h(8), ifd(4), tail.clone()].concat()), Ok(()), ".{ext}: the next IFD is inside the header");
            assert_eq!(header(ext, &[h(8), ifd(38), vec![0xFF, 0xFF], vec![0; 20]].concat()), Ok(()), ".{ext}: a later entry table runs past the end");
            assert!(header(ext, &[h(8), ifd(38), ifd(8), tail.clone()].concat()).is_err(), ".{ext}: the chain loops back");
            assert!(header(ext, &[h(8), ifd(8), tail.clone()].concat()).is_err(), ".{ext}: an IFD that is its own next");
        }
        // A chain longer than the walk goes is accepted, not rejected.
        let long: Vec<u8> = [h(8)].into_iter().chain((0..300u32).map(|i| ifd(8 + 30 * (i + 1)))).flatten().chain(tail.clone()).collect();
        assert_eq!(header("dng", &long), Ok(()), "a very long chain is not certainly broken");
        // The magic: 42 for most, 'RO'/'SR' for ORF, 0x55 for RW2, anything for 3fr and iiq.
        let magic = |ext, m| header(ext, &[tiff_header(true, m, 8), tiff_ifd(true, 1, 0)].concat());
        assert!(magic("nef", 43).is_err(), "a NEF is not a BigTIFF");
        assert!(magic("orf", 42).is_err(), "an ORF has its own magic");
        assert!(magic("rw2", 42).is_err(), "an RW2 has its own magic");
        assert!(magic("dng", 0).is_err());
    }

    #[test]
    fn jpeg_segments_must_stay_inside_the_file() {
        let soi = vec![0xFF, 0xD8];
        let app1 = jpeg_segment(0xE1, &[7u8; 400]);
        let sos = jpeg_segment(0xDA, &[1, 1, 0, 0, 0x3F, 0]);
        let ok = [soi.clone(), app1.clone(), sos.clone(), vec![0x12; 50]].concat();
        assert_eq!(header("jpg", &ok), Ok(()));
        assert!(header("jpg", &ok[..200]).is_err(), "cut inside a segment");
        assert!(header("jpg", &[soi.clone(), vec![0xFF, 0xE1, 0xFF, 0xFF], vec![0; 100]].concat()).is_err(), "a segment longer than the file");
        assert!(header("jpg", &[soi.clone(), vec![0xFF, 0xE1, 0x00, 0x01], sos.clone()].concat()).is_err(), "a segment length under 2");
        assert!(header("jpg", &[vec![0xFF, 0xD8, 0x00, 0x10], app1.clone()].concat()).is_err(), "SOI not followed by a marker");
        assert!(header("jpg", &[soi.clone(), app1.clone()].concat()).is_err(), "no scan at all");
        assert_eq!(header("jpg", &[soi.clone(), app1.clone(), vec![0, 0, 0], sos.clone(), vec![1; 9]].concat()), Ok(()), "padding between segments is not certainly broken");
    }

    #[test]
    fn png_avi_and_raf_signatures_are_checked() {
        let png = |first: Vec<u8>| [PNG_SIGNATURE.to_vec(), first, vec![0; 20]].concat();
        assert_eq!(header("png", &png(png_chunk(b"IHDR", &[0; 13]))), Ok(()));
        assert!(header("png", &png(png_chunk(b"IHDR", &[0; 12]))).is_err(), "IHDR is 13 bytes long");
        assert!(header("png", &png(png_chunk(b"IDAT", &[0; 13]))).is_err(), "IHDR comes first");
        assert!(header("png", &PNG_SIGNATURE).is_err(), "nothing after the signature");
        let mut avi = file("avi", b"data");
        avi[8..12].copy_from_slice(b"WAVE");
        assert!(header("avi", &avi).is_err(), "RIFF but not AVI");
        let mut raf = file("raf", b"data");
        raf[0] = b'f';
        assert!(header("raf", &raf).is_err(), "a changed signature");
    }

    /// Counts what is read, to show the check never takes the whole file.
    struct Counting<R> {
        inner: R,
        read: u64,
    }
    impl<R: Read> Read for Counting<R> {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(b)?;
            self.read += n as u64;
            Ok(n)
        }
    }
    impl<R: Seek> Seek for Counting<R> {
        fn seek(&mut self, p: std::io::SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(p)
        }
    }

    #[test]
    fn only_small_pieces_of_a_large_file_are_read() {
        for ext in CLASSES {
            let f = file(ext, &vec![3u8; 8 << 20]);
            let mut r = Counting { inner: Cursor::new(&f), read: 0 };
            assert_eq!(check_header_in(&mut r, f.len() as u64, ext), Ok(()), ".{ext}");
            assert!(r.read < 4096, ".{ext}: read {} bytes of {}", r.read, f.len());
        }
    }
}

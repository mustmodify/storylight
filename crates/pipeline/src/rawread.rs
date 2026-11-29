//! Reading a raw file ourselves, in 10 MiB chunks, so a decode can stop between
//! reads (docs/design/wanted-list-decodes.md, sections 3.4 and 4), and handing
//! rawler the bytes (`RawSource::new_from_shared_vec`) instead of letting it map
//! the file.
//!
//! A CR3 is read by its ranges ([`read_needed`]): the head of the file (every box
//! before the first `mdat`'s data), the raw track's sample and the CTMD sample,
//! found as rawler's CR3 decoder finds them. The embedded JPEG previews, 3 to 10
//! MB of a 45 to 55 MB file, are never read. Any other raw ([`read_whole`]) is
//! read whole, since only a container with a sample table says which bytes a
//! decode touches.
//!
//! rawler 0.8 panics on some corrupt CR3s (a CTMD sample that is zeroed, an
//! `ftyp` box under 16 bytes, an `mvhd` box of version 2 or more), so every call
//! into it from here runs under `guarded`, which turns a panic into an error.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail, ensure, Context, Result};
use rawler::decoders::{RawDecodeParams, WellKnownIFD};
use rawler::exif::Exif;
use rawler::formats::bmff::Bmff;
use rawler::formats::tiff::Value;
use rawler::rawsource::RawSource;
use rawler::tags::DngTag;
use rawler::{RawImage, RawlerError};

use crate::{CancelFlag, Cancelled};

/// The size of one read: 10 MiB. A decode checks its [`CancelFlag`] between reads,
/// so it stops within this many bytes of the flag being set.
pub const CHUNK: usize = 10 * 1024 * 1024;

/// A call into rawler, a panic in it turned into an error: one corrupt file
/// fails only itself.
fn guarded<T>(what: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(_) => Err(anyhow!("the decoder crashed on this file ({what})")),
    }
}

/// `len` zero bytes, or an error when there is no room for them: a huge file
/// named like a raw must not abort the process in the allocator.
fn zeroed(len: u64) -> Result<Vec<u8>> {
    let len = usize::try_from(len).map_err(|_| anyhow!("{len} bytes do not fit in memory"))?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(len).map_err(|e| anyhow!("no room for the {len} bytes of the file: {e}"))?;
    buf.resize(len, 0);
    Ok(buf)
}

/// All of `f`, read in reads of at most `chunk` bytes. The flag is checked before
/// each read.
pub fn read_whole<R: Read + Seek>(f: &mut R, chunk: usize, cancel: &CancelFlag) -> Result<Vec<u8>> {
    let len = f.seek(SeekFrom::End(0))?;
    f.seek(SeekFrom::Start(0))?;
    let mut buf = zeroed(len)?;
    let mut at = 0;
    while at < buf.len() {
        cancel.check()?;
        let n = chunk.min(buf.len() - at);
        f.read_exact(&mut buf[at..at + n])?;
        at += n;
    }
    Ok(buf)
}

/// Where the data of a BMFF file's first `mdat` starts, found by walking the
/// top-level boxes by their headers.
pub fn mdat_data_start<R: Read + Seek>(f: &mut R) -> Result<u64> {
    let len = f.seek(SeekFrom::End(0))?;
    let mut pos = 0;
    while len.saturating_sub(pos) >= 8 {
        f.seek(SeekFrom::Start(pos))?;
        let mut h = vec![];
        f.by_ref().take(16).read_to_end(&mut h)?;
        let (header, size) = match u32::from_be_bytes(h[0..4].try_into()?) {
            1 => {
                let wide: [u8; 8] = h.get(8..16).context("a box header cut short")?.try_into()?;
                (16, u64::from_be_bytes(wide))
            }
            0 => (8, len - pos),
            n => (8, u64::from(n)),
        };
        if &h[4..8] == b"mdat" {
            return Ok(pos + header);
        }
        ensure!(size >= header, "the box at {pos} is {size} bytes");
        pos = pos.checked_add(size).with_context(|| format!("the box at {pos} is {size} bytes"))?;
    }
    bail!("no mdat box")
}

/// Reads each `(offset, length)` range of `f` into `buf` at the same offset,
/// in reads of at most `chunk` bytes. The flag is checked before each read.
pub fn read_ranges<R: Read + Seek>(
    f: &mut R,
    buf: &mut [u8],
    ranges: &[(u64, u64)],
    chunk: usize,
    cancel: &CancelFlag,
) -> Result<()> {
    for &(offset, len) in ranges {
        let Some(end) = offset.checked_add(len).filter(|e| *e <= buf.len() as u64) else {
            bail!("the range {offset}+{len} is past the {} bytes of the buffer", buf.len());
        };
        f.seek(SeekFrom::Start(offset))?;
        let mut at = offset as usize;
        while at < end as usize {
            cancel.check()?;
            let n = chunk.min(end as usize - at);
            f.read_exact(&mut buf[at..at + n])?;
            at += n;
        }
    }
    Ok(())
}

/// The raw track's and the CTMD track's first sample (offset, length), found as
/// rawler's CR3 decoder finds them: the raw through the Canon box's CCDT record
/// of image type 0 (`CrxBix`), the CTMD as the track whose sample description is one.
pub fn sample_ranges(bmff: &Bmff) -> Result<Vec<(u64, u64)>> {
    let moov = &bmff.filebox.moov;
    let desc = moov.cr3desc.as_ref().context("the moov box has no Canon description")?;
    let raw = desc.cctp.ccdts.iter().find(|c| c.image_type == 0).context("no raw track record")?;
    let raw = (raw.trak_index as usize).checked_sub(1).and_then(|i| moov.traks.get(i));
    let ctmd = moov.traks.iter().find(|t| t.mdia.minf.stbl.stsd.ctmd.is_some());
    [raw.context("no raw track")?, ctmd.context("no CTMD track")?]
        .into_iter()
        .map(|trak| {
            let (offset, len) = trak.mdia.minf.stbl.get_sample_offset(1).context("the track has no sample")?;
            Ok((offset as u64, len as u64))
        })
        .collect()
}

/// A CR3's bytes with only the ones a decode touches read, at their own offsets
/// in a buffer the size of the file (the rest stays zero), in [`CHUNK`] reads:
/// the head, then the samples that rawler finds from it. Also how many bytes
/// were read.
pub fn read_needed<R: Read + Seek>(f: &mut R, cancel: &CancelFlag) -> Result<(Vec<u8>, u64)> {
    let len = f.seek(SeekFrom::End(0))?;
    let mut buf = zeroed(len)?;
    let head = mdat_data_start(f)?;
    read_ranges(f, &mut buf, &[(0, head)], CHUNK, cancel)?;
    let samples = guarded("reading the container", || {
        let bmff = Bmff::new(io::Cursor::new(&buf[..head as usize])).map_err(|e| anyhow!("bmff: {e:?}"))?;
        sample_ranges(&bmff)
    })?;
    read_ranges(f, &mut buf, &samples, CHUNK, cancel)?;
    let read = head + samples.iter().map(|s| s.1).sum::<u64>();
    Ok((buf, read))
}

/// The bytes of the raw in `f` that a decode needs: for a CR3 (an ISO base media
/// file, `ftyp` at byte 4) the ranges of [`read_needed`], for anything else the
/// whole file in [`CHUNK`] reads. The content decides, not the extension.
pub fn read_for_decode<R: Read + Seek>(f: &mut R, cancel: &CancelFlag) -> Result<Vec<u8>> {
    cancel.check()?;
    f.seek(SeekFrom::Start(0))?;
    let mut head = [0u8; 8];
    let mut got = 0;
    while got < head.len() {
        match f.read(&mut head[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    f.seek(SeekFrom::Start(0))?;
    if got == head.len() && &head[4..8] == b"ftyp" {
        read_needed(f, cancel).map(|(buf, _)| buf)
    } else {
        read_whole(f, CHUNK, cancel)
    }
}

/// Decode what [`read_for_decode`] read from `f`: the raw image and the EXIF that
/// rawler reads with it. `path` names the file in errors only. The flag is checked
/// between the reads, and after the header and metadata, before the decompress.
pub fn decode_reader<R: Read + Seek>(f: &mut R, path: &Path, cancel: &CancelFlag) -> Result<(RawImage, Exif)> {
    let bytes = read_for_decode(f, cancel).with_context(|| format!("failed to read {}", path.display()))?;
    let source = RawSource::new_from_shared_vec(Arc::new(bytes)).with_path(path);
    decode_source(&source, cancel).with_context(|| format!("failed to decode {}", path.display()))
}

/// [`decode_reader`] on the file at `path`.
pub fn decode_chunked(path: &Path, cancel: &CancelFlag) -> Result<(RawImage, Exif)> {
    let mut f = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    decode_reader(&mut f, path, cancel)
}

/// Where `decode_source` leaves the frame's ISO in `raw.dng_tags` (a number outside the DNG tags, in the private range).
pub const ISO_TAG: u16 = 0xFFE1;

/// rawler's header and metadata, then the decompress, on bytes already in memory.
/// A file whose metadata will not read decodes anyway, with no EXIF (the
/// orientation falls back to none), as the mapped decode does.
pub fn decode_source(source: &RawSource, cancel: &CancelFlag) -> Result<(RawImage, Exif)> {
    guarded("decoding", || {
        let params = RawDecodeParams::default();
        let decoder = rawler::get_decoder(source)?;
        let exif = decoder.raw_metadata(source, &params).map(|m| m.exif).unwrap_or_default();
        cancel.check()?;
        let token = rawler::cancel::CancellationToken::from_atomic(cancel.shared());
        let mut raw = match decoder.raw_image_cancellable(source, &params, false, &token) {
            Err(RawlerError::Cancelled) => return Err(Cancelled.into()),
            raw => raw?,
        };
        // rawler reads a DNG's BaselineExposure but does not leave it on the decode; a merged
        // float DNG needs it (`baseline_gain` in lib.rs).
        if let Some(stops) = baseline_exposure_of(decoder.as_ref()) {
            raw.dng_tags.insert(DngTag::BaselineExposure as u16, Value::Float(vec![stops]));
        }
        // The ISO rides along for the baseline exposure by ISO (`iso_baseline_gain` in lib.rs, #544).
        if let Some(iso) = exif.iso_speed.or(exif.iso_speed_ratings.map(u32::from)).filter(|&i| i > 0) {
            raw.dng_tags.insert(ISO_TAG, Value::Float(vec![iso as f32]));
        }
        if let Some(multi) = multi_exposure_of(decoder.as_ref()) {
            unbake_multiple_exposure(&mut raw, &multi);
        }
        Ok((raw, exif))
    })
}

/// Canon's MultiExp maker-note entry (0x4021) of a CR3, as the shorts it holds: `[size, on, control, shots, shot]`
/// (`[20, 1, 1, 4, 3]` is on, control 1, the third of 4 shots; every normal frame reads `[20, 0, 0, 0, 1]`). `Some`
/// only when a multiple exposure is on. A CR2's MultiExp is not read: its blend has not been measured.
fn multi_exposure_of(decoder: &dyn rawler::decoders::Decoder) -> Option<Vec<u16>> {
    use rawler::analyze::FormatDump;
    use rawler::formats::tiff::reader::TiffReader;
    if decoder.format_hint() != rawler::decoders::FormatHint::CR3 {
        return None;
    }
    let FormatDump::Cr3(dump) = decoder.format_dump() else { return None };
    let entry = dump.filebox.moov.cr3desc.as_ref()?.cmt3.tiff.root_ifd().get_entry(0x4021u16)?;
    let v: Vec<u16> = (0..entry.value.count()).map(|i| entry.value.force_u16(i)).collect();
    (v.get(1).copied().unwrap_or(0) != 0).then_some(v)
}

/// A blended multiple exposure holds white-balanced data under the as-shot white balance in its metadata (#712: the
/// camera bakes the balance in when it averages, and writes the same coefficients it would for one shot), so the
/// pipeline would apply the balance twice and the picture would come out violet. Take it out again, so the frame is an
/// ordinary raw: every site's signal above its black is divided by its channel's coefficient (green = 1), and the
/// metadata stays as the camera wrote it (the matrix solve, As Shot, auto white balance and the eyedropper read it).
///
/// A clipped red or blue site then sits below the white level, so the decode leaves four white levels (the white level,
/// then the clip points of red, green and blue: [`channel_whites`]).
///
/// Measured only for control 1 (the average of the shots, `multi[2]`); the other blends (additive, bright, dark) may
/// store their data differently, so the mode is logged and a file of another mode that looks wrong is to be measured
/// with the `black_probe` example.
fn unbake_multiple_exposure(raw: &mut RawImage, multi: &[u16]) {
    let wb = raw.wb_coeffs;
    let ok = |c: f32| c.is_finite() && c > 0.0;
    if !(ok(wb[0]) && ok(wb[1]) && ok(wb[2])) || raw.cpp != 1 {
        eprintln!("multiple exposure {multi:?}: no usable white balance {wb:?}, left as it is");
        return;
    }
    let rawler::RawImageData::Integer(data) = &mut raw.data else { return };
    eprintln!("multiple exposure {multi:?}: taking the baked-in white balance {wb:?} out (control {}; only 1 is measured)", multi.get(2).copied().unwrap_or(0));
    let (w, h) = (raw.width, raw.height);
    let mult = [wb[0] / wb[1], 1.0, wb[2] / wb[1]];
    let cfa = &raw.camera.cfa;
    let black = &raw.blacklevel;
    let black_at = |y: usize, x: usize| {
        let (bw, bh) = (black.width.max(1), black.height.max(1));
        black.levels.get((y % bh) * bw + x % bw).or(black.levels.first()).map_or(0.0, |b| b.as_f32())
    };
    unbake_plane(data, w, h, &|y, x| cfa.color_at(y, x), &black_at, mult);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32);
    let b0 = black_at(0, 0);
    let clip = |m: f32| (b0 + (white as f32 - b0) / m).round() as u32;
    raw.whitelevel = rawler::rawimage::WhiteLevel(vec![white, clip(mult[0]), clip(mult[1]), clip(mult[2])]);
}

/// The clip point of each colour of a decoded raw: `[red, green, blue]`. One white level for every channel, unless the
/// decode left four ([`unbake_multiple_exposure`]). The same rule as the library's `channel_whites`, which the library's
/// raw clip probe uses (the library cannot depend on this crate).
pub fn channel_whites(raw: &RawImage) -> [u32; 3] {
    match raw.whitelevel.0.as_slice() {
        [_, r, g, b] => [*r, *g, *b],
        w => [w.first().copied().unwrap_or(u16::MAX as u32); 3],
    }
}

/// #1000: where a body's data REALLY tops out, as a raw sample value, when it is linear above the white level the file states. The Canon EOS R5
/// states 14008 (ISO 100) or 14888 (every other ISO) but its samples go on to 16382/16383, and they stay linear on the way: measured on 243 R5 raws
/// of E:\research\1000 (step1.md; R/G and B/G against each frame's own reference below the stated white, 1.000 = linear). ISO 125 to 12800 (137
/// frames): 0.994 to 1.005 through 15500-15999, within 1% to 16000. ISO 100 (59 frames): 1.003 just under the stated white, 1.010 at 14500-14999
/// (the last bin within 1%), 1.014 at 15000, 1.019 at 15500-15999: so 15000. The stated white tells the band (ISO is not on the decoded raw), so a
/// raw whose white is neither is not an R5 band we measured. Highlight reconstruction treats a channel as clipped from here, not from the stated
/// white: 0.10 EV more highlight at ISO 100 and 0.12 EV at ISO 125 and up that used to be flattened (the sensor's pile-up would give 0.16 to 0.23,
/// but the last stretch is not measured). Any other body, the 5D III included (its pile-up is 0.02 EV above its white), has none and is
/// clipped as before. Held for JW's say (store 228): a highlight change is a picture change.
pub fn real_top(make: &str, model: &str, stated_white: u32) -> Option<u32> {
    let canon = make.trim().eq_ignore_ascii_case("canon");
    let r5 = model.trim().trim_start_matches("Canon").trim().eq_ignore_ascii_case("EOS R5");
    match (canon && r5, stated_white) {
        (true, 14008) => Some(15000),
        (true, 14888) => Some(16000),
        _ => None,
    }
}

/// [`real_top`] in the demosaic's normalised units ((value - black) / (white - black)): above 1.0 for a body with an entry, 0.0 for one without (the
/// shader and [`crate::reconstruct_highlights_at`] read anything not above 1.0 as "the stated white").
pub fn top_in_units(make: &str, model: &str, white: f32, black: f32) -> f32 {
    match real_top(make, model, white as u32) {
        Some(top) if white > black => (top as f32 - black) / (white - black),
        _ => 0.0,
    }
}

/// `v' = black + (v - black) / mult[colour]` over a `w` x `h` plane; `colour_at` is 0 red, 2 blue, anything else green.
fn unbake_plane(
    data: &mut [u16],
    w: usize,
    h: usize,
    colour_at: &dyn Fn(usize, usize) -> usize,
    black_at: &dyn Fn(usize, usize) -> f32,
    mult: [f32; 3],
) {
    for y in 0..h {
        for x in 0..w {
            let m = mult[match colour_at(y, x) {
                0 => 0,
                2 => 2,
                _ => 1,
            }];
            if m == 1.0 {
                continue;
            }
            let b = black_at(y, x);
            let v = &mut data[y * w + x];
            *v = (b + (*v as f32 - b) / m).round().clamp(0.0, 65535.0) as u16;
        }
    }
}

/// A DNG's `BaselineExposure` in stops, from the file's root tags; None for any other raw.
fn baseline_exposure_of(decoder: &dyn rawler::decoders::Decoder) -> Option<f32> {
    let ifd = decoder.ifd(WellKnownIFD::VirtualDngRootTags).ok()??;
    ifd.get_entry(DngTag::BaselineExposure)?.value.get_f32(0).ok()?
}

/// The names of the fields, other than the pixels, in which two decodes of
/// one CR3 differ: the white balance, levels, areas, orientation and exif,
/// which rawler reads from the CTMD sample and the head, not from the raw track.
pub fn metadata_differences((a, a_exif): (&RawImage, &Exif), (b, b_exif): (&RawImage, &Exif)) -> Vec<&'static str> {
    // A NaN channel is not `==` itself, so the white balance is compared by its bits.
    let wb = |r: &RawImage| r.wb_coeffs.map(f32::to_bits);
    [
        ("wb_coeffs", wb(a) != wb(b)),
        ("blacklevel", a.blacklevel != b.blacklevel),
        ("whitelevel", a.whitelevel != b.whitelevel),
        ("active_area", a.active_area != b.active_area),
        ("crop_area", a.crop_area != b.crop_area),
        ("orientation", a.orientation != b.orientation),
        ("exif", a_exif != b_exif),
    ]
    .into_iter()
    .filter_map(|(name, differs)| differs.then_some(name))
    .collect()
}

/// Stand-ins for a file that tests of the readers use: a stream that costs
/// nothing to be 50 MB long, and a wrapper that notes every read.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// `len` bytes that begin with `head` and are zeros after it, held as a counter.
    pub struct Fake {
        head: Vec<u8>,
        len: u64,
        pos: u64,
    }

    impl Fake {
        pub fn new(head: &[u8], len: u64) -> Self {
            Self { head: head.to_vec(), len, pos: 0 }
        }
    }

    impl Read for Fake {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = (out.len() as u64).min(self.len.saturating_sub(self.pos)) as usize;
            out[..n].fill(0);
            let from = (self.pos as usize).min(self.head.len());
            let shown = (self.head.len() - from).min(n);
            out[..shown].copy_from_slice(&self.head[from..from + shown]);
            self.pos += n as u64;
            Ok(n)
        }
    }

    impl Seek for Fake {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            let at = match to {
                SeekFrom::Start(n) => n as i64,
                SeekFrom::End(n) => self.len as i64 + n,
                SeekFrom::Current(n) => self.pos as i64 + n,
            };
            self.pos = u64::try_from(at).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            Ok(self.pos)
        }
    }

    /// Notes every read of the stream it wraps (where it started, how many bytes
    /// it returned) and, if told to, sets a flag once the n-th read is done.
    pub struct Spy<R> {
        inner: R,
        pub reads: Vec<(u64, usize)>,
        trip: Option<(CancelFlag, usize)>,
    }

    impl<R: Read + Seek> Spy<R> {
        pub fn new(inner: R) -> Self {
            Self { inner, reads: vec![], trip: None }
        }

        /// Set `flag` as soon as the `after`-th read is done.
        pub fn trips(mut self, flag: &CancelFlag, after: usize) -> Self {
            self.trip = Some((flag.clone(), after));
            self
        }

        /// Bytes read so far.
        pub fn total(&self) -> usize {
            self.reads.iter().map(|r| r.1).sum()
        }

        pub fn largest(&self) -> usize {
            self.reads.iter().map(|r| r.1).max().unwrap_or(0)
        }
    }

    impl<R: Read + Seek> Read for Spy<R> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let at = self.inner.stream_position()?;
            let n = self.inner.read(out)?;
            self.reads.push((at, n));
            if let Some((flag, after)) = &self.trip {
                if self.reads.len() == *after {
                    flag.set();
                }
            }
            Ok(n)
        }
    }

    impl<R: Read + Seek> Seek for Spy<R> {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.inner.seek(to)
        }
    }

    /// `len` bytes none of which is zero, no two neighbours alike.
    pub fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251 + 1) as u8).collect()
    }

    /// An ISO base media box: its size and type, then `body` bytes (the 64-bit
    /// size form when `wide`).
    pub fn bmff_box(typ: &[u8; 4], body: usize, wide: bool) -> Vec<u8> {
        let mut b = vec![];
        if wide {
            b.extend(1u32.to_be_bytes());
            b.extend(typ);
            b.extend((16 + body as u64).to_be_bytes());
        } else {
            b.extend((8 + body as u32).to_be_bytes());
            b.extend(typ);
        }
        b.resize(b.len() + body, 7);
        b
    }
}

#[cfg(test)]
mod tests {
    /// #1000: the R5's real top by band (its stated white tells the band: 14008 is ISO 100, 14888 every other ISO), from the measured linearity (E:\research\1000\step1.md);
    /// any other body, and an R5 whose stated white is neither, has none, so it is clipped exactly as before.
    #[test]
    fn the_r5_has_a_real_top_per_band_and_no_other_body_does() {
        assert_eq!(real_top("Canon", "EOS R5", 14008), Some(15000), "ISO 100: linear within 1% to 15000");
        assert_eq!(real_top("Canon", "EOS R5", 14888), Some(16000), "ISO 125 and up: linear within 1% to 16000");
        assert_eq!(real_top("Canon", "EOS 5D Mark III", 11900), None, "the 5D III is unchanged (0.02 EV, nothing to gain)");
        assert_eq!(real_top("Canon", "EOS R5", 12000), None, "an R5 with another white level: not measured");
        assert_eq!(real_top("NIKON CORPORATION", "NIKON Z 8", 14008), None);
        let u = top_in_units("Canon", "EOS R5", 14008.0, 512.0);
        assert!((u - (15000.0 - 512.0) / (14008.0 - 512.0)).abs() < 1e-6, "ISO 100 in the demosaic's units: {u}");
        let u = top_in_units("Canon", "EOS R5", 14888.0, 2048.0);
        assert!((u - (16000.0 - 2048.0) / (14888.0 - 2048.0)).abs() < 1e-6, "ISO 125+ in the demosaic's units: {u}");
        assert_eq!(top_in_units("Canon", "EOS 5D Mark III", 11900.0, 1024.0), 0.0, "no entry reads as 0: the shader takes 0 as 1.0");
    }

    use super::testing::*;
    use super::*;
    use crate::Cancelled;
    use io::Cursor;

    /// #712: a baked-in white balance comes out of the plane: red and blue are divided above their black, green and
    /// the black itself stay, and the ratios between the channels return to the unbalanced ones.
    #[test]
    fn an_unbaked_plane_has_its_channels_back_in_their_sensor_ratios() {
        // RGGB, black 2048. A grey that the sensor saw as R 649, G 1093, B 405 above black was written balanced:
        // R x1.72, G x1, B x2.46.
        let (black, w, h) = (2048.0f32, 4usize, 4usize);
        let balanced = |y: usize, x: usize| -> u16 {
            let above = match (y % 2, x % 2) {
                (0, 0) => 649.0 * 1.72,
                (1, 1) => 405.0 * 2.46,
                _ => 1093.0,
            };
            (black + above).round() as u16
        };
        let colour = |y: usize, x: usize| match (y % 2, x % 2) {
            (0, 0) => 0,
            (1, 1) => 2,
            _ => 1,
        };
        let mut data: Vec<u16> = (0..h).flat_map(|y| (0..w).map(move |x| (y, x))).map(|(y, x)| balanced(y, x)).collect();
        unbake_plane(&mut data, w, h, &colour, &|_, _| black, [1.72, 1.0, 2.46]);
        let above = |y: usize, x: usize| data[y * w + x] as f32 - black;
        let tol = |got: f32, want: f32| ((got - want) / want).abs() < 0.01;
        assert!(tol(above(0, 0), 649.0), "red {}", above(0, 0));
        assert!(tol(above(1, 1), 405.0), "blue {}", above(1, 1));
        assert!(tol(above(0, 1), 1093.0) && tol(above(1, 0), 1093.0), "green is untouched");
        assert!(tol(above(1, 0) / above(0, 0), 1.68) && tol(above(1, 0) / above(1, 1), 2.70), "the sensor's ratios are back");
        // The black itself stays, and a site below it does not wrap.
        let mut low = vec![2048u16, 2000, 2048, 2048];
        unbake_plane(&mut low, 2, 2, &colour, &|_, _| black, [1.72, 1.0, 2.46]);
        assert_eq!(low[0], 2048);
        assert_eq!(low[1], 2000, "green is as it was");
    }

    /// A frame with nothing multiplied (every coefficient 1) is bit for bit what it was.
    #[test]
    fn unbaking_with_unit_coefficients_changes_nothing() {
        let mut data: Vec<u16> = (0..64u16).map(|i| i * 251).collect();
        let before = data.clone();
        unbake_plane(&mut data, 8, 8, &|y, x| (y % 2) * 2 * ((x + 1) % 2), &|_, _| 512.0, [1.0, 1.0, 1.0]);
        assert_eq!(data, before);
    }

    fn is_cancelled(e: &anyhow::Error) -> bool {
        e.downcast_ref::<Cancelled>().is_some()
    }

    /// The reader hands back the stream, byte for byte, in reads of at most a
    /// chunk and each byte once, at the sizes where a boundary goes wrong: empty,
    /// shorter than a chunk, exactly a chunk, one byte short of two, and a size
    /// that is no multiple of a chunk.
    #[test]
    fn the_whole_stream_comes_back_in_reads_no_larger_than_a_chunk() {
        let chunk = 1000;
        for len in [0usize, 100, chunk, 2 * chunk - 1, 3 * chunk + 123] {
            let bytes = pattern(len);
            let mut f = Spy::new(Cursor::new(bytes.clone()));
            let got = read_whole(&mut f, chunk, &CancelFlag::default()).unwrap();
            assert!(got == bytes, "{len} bytes: got {} bytes, or other bytes", got.len());
            assert!(f.largest() <= chunk, "{len} bytes: a read of {} bytes", f.largest());
            assert_eq!(f.total(), len, "{len} bytes: each read once");
        }
    }

    /// Plan test 9: a 50 MB file read with the flag set while the second chunk is
    /// read stops there, having read no more than three chunks; the same for the
    /// ranges of a CR3; and a flag that is set before the first read stops the
    /// decode's read before it reads a byte.
    #[test]
    fn a_read_stops_within_a_chunk_of_the_flag_being_set() {
        const FIFTY_MB: u64 = 50 * 1024 * 1024;
        let flag = CancelFlag::default();
        let mut f = Spy::new(Fake::new(&[], FIFTY_MB)).trips(&flag, 2);
        let err = read_whole(&mut f, CHUNK, &flag).err().expect("the flag was set during chunk 2");
        assert!(is_cancelled(&err), "{err:#}");
        assert!(f.total() <= 30 * 1024 * 1024, "read {} MB of a 50 MB file after the flag was set", f.total() >> 20);
        assert!(f.largest() <= CHUNK, "a read of {} bytes", f.largest());

        let flag = CancelFlag::default();
        let mut f = Spy::new(Cursor::new(pattern(10_000))).trips(&flag, 1);
        let mut buf = vec![0u8; 10_000];
        let err = read_ranges(&mut f, &mut buf, &[(0, 3_000)], 1_000, &flag).expect_err("the flag was set during chunk 1");
        assert!(is_cancelled(&err), "{err:#}");
        assert!(f.total() <= 2_000, "read {} bytes of the range after the flag was set", f.total());

        let flag = CancelFlag::default();
        flag.set();
        let mut f = Spy::new(Fake::new(b"\0\0\0\x18ftypcrx ", FIFTY_MB));
        let err = read_for_decode(&mut f, &flag).err().expect("set before the first read");
        assert!(is_cancelled(&err), "{err:#}");
        assert!(f.reads.is_empty(), "read {} bytes after the flag was set", f.total());
    }

    /// Streams with no room for a box header: empty, cut inside the first
    /// box's header, and cut inside a 64-bit header. `decode_raw`'s own 16-byte
    /// header check refuses the first two before
    /// a read starts, so the readers are put to them here.
    fn too_short_for_a_box() -> [(&'static str, Vec<u8>); 3] {
        [
            ("an empty stream", vec![]),
            ("a stream cut inside a box header", bmff_box(b"ftyp", 16, false)[..7].to_vec()),
            ("a 64-bit box header cut short", [1u32.to_be_bytes().to_vec(), b"mdat".to_vec(), vec![0; 4]].concat()),
        ]
    }

    /// The data of the first `mdat` starts after every box before it and after
    /// its own header, whichever size form that header has; no `mdat`, a stream
    /// too short for a box header, or a box too small to hold its own header, is
    /// an error rather than a panic or a loop.
    #[test]
    fn the_mdat_data_starts_after_the_boxes_before_it_and_its_header() {
        for wide in [false, true] {
            let mut file = [bmff_box(b"ftyp", 16, false), bmff_box(b"moov", 1000, false), bmff_box(b"uuid", 3000, false)].concat();
            let header = if wide { 16 } else { 8 };
            let want = file.len() as u64 + header;
            file.extend(bmff_box(b"mdat", 5000, wide));
            file.extend(bmff_box(b"mdat", 10, false));
            let got = mdat_data_start(&mut Cursor::new(&file)).unwrap();
            assert_eq!(got, want, "wide header {wide}");
        }
        let no_mdat = [bmff_box(b"ftyp", 16, false), bmff_box(b"moov", 100, false)].concat();
        assert!(mdat_data_start(&mut Cursor::new(&no_mdat)).is_err(), "a file with no mdat");
        for (name, short) in too_short_for_a_box() {
            assert!(mdat_data_start(&mut Cursor::new(&short)).is_err(), "{name}");
        }
        let mut stuck = bmff_box(b"ftyp", 16, false);
        stuck.extend([0, 0, 0, 1, b'f', b'r', b'e', b'e', 0, 0, 0, 0, 0, 0, 0, 0]);
        stuck.extend(bmff_box(b"mdat", 10, false));
        assert!(mdat_data_start(&mut Cursor::new(&stuck)).is_err(), "a box of size 0 that never moves on");
    }

    /// The ranged read itself, not only `decode_raw` in front of it, answers a
    /// stream with no room for a box header with an error.
    #[test]
    fn a_stream_too_short_for_a_box_header_is_an_error_from_the_ranged_read() {
        for (name, short) in too_short_for_a_box() {
            assert!(read_needed(&mut Cursor::new(short), &CancelFlag::default()).is_err(), "{name}");
        }
    }

    /// Only the given ranges are read, each at its own offset and none in a
    /// read larger than `chunk` (the cancel granularity); a range past the end of
    /// the buffer is an error.
    #[test]
    fn ranges_are_read_in_chunks_and_nothing_else_is() {
        let bytes = pattern(10_000);
        let ranges = [(0u64, 100u64), (2_000, 3_001), (9_990, 10)];
        let mut f = Spy::new(Cursor::new(bytes.clone()));
        let mut buf = vec![0u8; bytes.len()];
        read_ranges(&mut f, &mut buf, &ranges, 1_000, &CancelFlag::default()).unwrap();
        for (i, b) in buf.iter().enumerate() {
            let wanted = ranges.iter().any(|&(o, n)| (o..o + n).contains(&(i as u64)));
            assert_eq!(*b, if wanted { bytes[i] } else { 0 }, "byte {i}");
        }
        assert!(f.largest() <= 1_000, "a read of {} bytes", f.largest());
        let mut f = Cursor::new(bytes);
        assert!(read_ranges(&mut f, &mut buf, &[(9_990, 11)], 1_000, &CancelFlag::default()).is_err(), "a range past the end");
    }

    /// A one-pixel raw whose white balance has a NaN fourth channel, enough for [`RawImage::new`].
    fn tiny_raw() -> RawImage {
        use rawler::decoders::Camera;
        use rawler::pixarray::PixU16;
        use rawler::rawimage::{RawPhotometricInterpretation, WhiteLevel};
        RawImage::new(
            Camera::default(),
            PixU16::new_with(vec![7], 1, 1),
            1,
            [2.0, 1.0, 1.5, f32::NAN],
            RawPhotometricInterpretation::BlackIsZero,
            None,
            Some(WhiteLevel::new(vec![16383])),
            false,
        )
    }

    /// Two decodes of one photo that agree report nothing (a NaN white balance
    /// channel, which is `!=` itself, included); each field the decode takes
    /// from the metadata is reported by name when it alone differs, and
    /// several at once are all reported.
    #[test]
    fn a_ranged_decode_that_misses_metadata_is_told_apart_from_the_whole_file_decode() {
        use rawler::imgop::{Dim2, Point, Rect};
        use rawler::rawimage::{BlackLevel, WhiteLevel};
        use rawler::Orientation;
        let (raw, exif) = (tiny_raw(), Exif::default());
        assert_eq!(metadata_differences((&raw, &exif), (&raw.clone(), &exif.clone())), Vec::<&str>::new(), "the same decode");

        // What rawler's CR3 decoder falls back to when the CTMD it parses holds no white balance.
        let mut fallback = raw.clone();
        fallback.wb_coeffs = [1.0, 1.0, 1.0, f32::NAN];
        assert_eq!(metadata_differences((&fallback, &exif), (&raw, &exif)), ["wb_coeffs"]);

        let rect = Some(Rect::new(Point::new(1, 2), Dim2::new(3, 4)));
        let mut other = raw.clone();
        other.blacklevel = BlackLevel::new(&[512u16], 1, 1, 1);
        assert_eq!(metadata_differences((&other, &exif), (&raw, &exif)), ["blacklevel"]);
        let mut other = raw.clone();
        other.whitelevel = WhiteLevel::new(vec![15000]);
        assert_eq!(metadata_differences((&other, &exif), (&raw, &exif)), ["whitelevel"]);
        let mut other = raw.clone();
        other.active_area = rect;
        assert_eq!(metadata_differences((&other, &exif), (&raw, &exif)), ["active_area"]);
        let mut other = raw.clone();
        other.crop_area = rect;
        assert_eq!(metadata_differences((&other, &exif), (&raw, &exif)), ["crop_area"]);
        let mut other = raw.clone();
        other.orientation = Orientation::Rotate90;
        assert_eq!(metadata_differences((&other, &exif), (&raw, &exif)), ["orientation"]);
        let rotated = Exif { orientation: Some(6), ..Exif::default() };
        assert_eq!(metadata_differences((&raw, &rotated), (&raw, &exif)), ["exif"]);

        let mut several = fallback.clone();
        several.crop_area = rect;
        assert_eq!(metadata_differences((&several, &rotated), (&raw, &exif)), ["wb_coeffs", "crop_area", "exif"]);
    }

    /// Plan test 13: a raw that is not a CR3 (a TIFF-based one, a DNG or a CR2,
    /// either byte order) and a file that is no container at all, whatever its
    /// extension says, is read whole: one short look at the front, then every
    /// byte front to back in chunks, never a range.
    #[test]
    fn a_raw_that_is_not_a_cr3_takes_the_whole_file_chunked_read() {
        let len = 2 * CHUNK as u64 + 12_345;
        let heads: [(&str, &[u8]); 3] = [
            ("a little-endian TIFF raw", b"II*\0\x10\0\0\0CR\x02\0"),
            ("a big-endian TIFF raw", b"MM\0*\0\0\0\x08"),
            ("a file that is no container", b"this is not a raw file"),
        ];
        for (name, head) in heads {
            let mut f = Spy::new(Fake::new(head, len));
            let got = read_for_decode(&mut f, &CancelFlag::default()).unwrap();
            assert_eq!(got.len() as u64, len, "{name}: the whole file");
            assert!(got.starts_with(head), "{name}: the bytes are the file's");
            let (look, sweep) = f.reads.split_first().expect("it read something");
            assert!(look.0 == 0 && look.1 <= 16, "{name}: one short look at the front first, got {look:?}");
            let c = CHUNK as u64;
            assert_eq!(sweep, [(0, CHUNK), (c, CHUNK), (2 * c, 12_345)], "{name}: front to back in chunks");
        }
    }
}

//! Reading a raw in chunks and stopping a decode that is no longer wanted: tests
//! 9 and 13 of docs/design/wanted-list-decodes.md, section 6. The tests that
//! need a real raw (a CR3, or a CR2 or DNG) report SKIP when there is none (a
//! fresh clone has no raws): point `STORYLIGHT_TEST_RAW` at one, which is only
//! read.

use super::*;
use crate::rawread::testing::*;
use crate::rawread::{
    decode_reader, decode_source, mdat_data_start, metadata_differences, read_for_decode, read_needed, sample_ranges, CHUNK,
};
use rawler::decoders::RawDecodeParams;
use rawler::formats::bmff::Bmff;
use rawler::rawsource::RawSource;
use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;

fn is_cancelled(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Cancelled>().is_some()
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sl-raw-reads-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn set_flag() -> CancelFlag {
    let flag = CancelFlag::default();
    flag.set();
    flag
}

/// A real raw for the tests that need one, a CR3 or (`cr3` false) any other raw:
/// `STORYLIGHT_TEST_RAW` when it names a raw of that kind, else the first one in
/// the git-ignored `live-tests/`. The raws are read, never written. `None` is
/// the test's SKIP.
fn corpus_raw(cr3: bool) -> Option<PathBuf> {
    let is_wanted = |p: &Path| {
        let ext = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
        if cr3 {
            ext == "cr3"
        } else {
            ["cr2", "dng", "nef", "arw", "raf", "rw2", "orf", "pef"].contains(&ext.as_str())
        }
    };
    if let Some(p) = std::env::var_os("STORYLIGHT_TEST_RAW").map(PathBuf::from).filter(|p| is_wanted(p) && p.is_file()) {
        return Some(p);
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("live-tests");
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| is_wanted(p)).collect();
    found.sort();
    found.into_iter().next()
}

const SKIP_CR3: &str = "SKIP: no CR3 (set STORYLIGHT_TEST_RAW to one, or put one in crates/pipeline/live-tests)";

/// Two decodes of one file agree in everything the app uses: the Bayer plane, the
/// size, orientation, levels, crop, the demosaic uniform and the colour profile.
fn assert_same_decode(mapped: &DecodedRaw, chunked: &DecodedRaw) {
    assert!(mapped.bayer == chunked.bayer, "decode_raw: other pixels");
    assert_eq!((mapped.full_w, mapped.full_h, mapped.orientation), (chunked.full_w, chunked.full_h, chunked.orientation));
    assert_eq!((mapped.white, mapped.crop), (chunked.white, chunked.crop));
    assert_eq!(bytemuck::bytes_of(&mapped.uniform), bytemuck::bytes_of(&chunked.uniform), "decode_raw: other demosaic uniform");
    assert_eq!(
        (&mapped.camera_model, &mapped.profile_name, &mapped.look_data),
        (&chunked.camera_model, &chunked.profile_name, &chunked.look_data),
        "decode_raw: other camera or profile"
    );
}

/// The raw at `path`, as a portrait, decodes alike on both reads and reports that
/// orientation on both. The orientation is in the file's EXIF (the first IFD of a
/// TIFF-based raw, the `CMT1` box in the head of a CR3) and the raws of the corpus
/// are landscape, so the copy in the temp folder says 6; the original is only read.
fn assert_a_turned_copy_decodes_alike(path: &Path, tag: &str) {
    let mut bytes = std::fs::read(path).unwrap();
    let tiff = if &bytes[4..8] == b"ftyp" {
        bytes.windows(4).take(1 << 20).position(|w| w == b"CMT1").expect("the head of a CR3 has a CMT1 box") + 4
    } else {
        0
    };
    let big = &bytes[tiff..tiff + 2] == b"MM";
    // The `n` bytes at `at` as a number, in the file's byte order.
    let int = |b: &[u8], at: usize, n: usize| (0..n).fold(0, |v, i| v * 256 + b[if big { at + i } else { at + n - 1 - i }] as usize);
    let ifd = tiff + int(&bytes, tiff + 4, 4);
    let orientation = (0..int(&bytes, ifd, 2))
        .map(|i| ifd + 2 + 12 * i)
        .find(|&entry| int(&bytes, entry, 2) == 0x0112)
        .expect("the EXIF has an orientation");
    bytes[orientation + 8..orientation + 10].copy_from_slice(&if big { 6u16.to_be_bytes() } else { 6u16.to_le_bytes() });

    let dir = scratch(tag);
    let turned = dir.join(path.file_name().unwrap());
    std::fs::write(&turned, &bytes).unwrap();
    let never = CancelFlag::default();
    let mapped = Viewport::decode_raw(&turned, None, &never, true).expect("decode_raw, mapped, turned copy");
    let chunked = Viewport::decode_raw(&turned, None, &never, false).expect("decode_raw, chunked, turned copy");
    assert_eq!((mapped.orientation, chunked.orientation), (6, 6), "the orientation the copy's EXIF says");
    assert_same_decode(&mapped, &chunked);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Each case written to `dir` (as a file with extension `ext`) and decoded by
/// `decode_raw` on the chunked read: the bytes are no whole raw, so each must be
/// an `Err`, and none may be a panic out of the call.
fn assert_each_is_an_error_and_none_a_panic<N: AsRef<str>>(dir: &Path, ext: &str, cases: Vec<(N, Vec<u8>)>) {
    for (i, (name, bytes)) in cases.iter().enumerate() {
        let (name, p) = (name.as_ref(), dir.join(format!("{i}.{ext}")));
        std::fs::write(&p, bytes).unwrap();
        let run = std::panic::catch_unwind(|| Viewport::decode_raw(&p, None, &CancelFlag::default(), false).map(|_| ()));
        match run {
            Ok(Err(_)) => {}
            Ok(Ok(())) => panic!("{name}: decoded as if it were a whole raw"),
            Err(_) => panic!("{name}: decode_raw panicked"),
        }
    }
}

/// A 4x4 raw plane with a camera that has a Bayer pattern and no other colour data, enough for the half of
/// `decode_raw` that comes after rawler.
fn small_raw() -> rawler::RawImage {
    use rawler::decoders::Camera;
    use rawler::pixarray::PixU16;
    use rawler::rawimage::{RawPhotometricInterpretation, WhiteLevel};
    // A plain Bayer pattern: a raw with no colour pattern at all is refused before the stages this test reaches (#426).
    let mut camera = Camera::default();
    camera.cfa = rawler::CFA::new("RGGB");
    rawler::RawImage::new(
        camera,
        PixU16::new_with(vec![100; 16], 4, 4),
        1,
        [2.0, 1.0, 1.5, f32::NAN],
        RawPhotometricInterpretation::BlackIsZero,
        None,
        Some(WhiteLevel::new(vec![16383])),
        false,
    )
}

/// Plan test 9, the stage after rawler: a flag that is set when the decompress is
/// over stops the decode before the profile stage and the packing of the plane.
/// The same raw with the flag clear goes through.
#[test]
fn a_decode_stops_before_the_profile_when_the_flag_is_set() {
    let d = Viewport::finish_raw(small_raw(), 1, None, 0.0, &CancelFlag::default()).expect("a clear flag goes through");
    assert_eq!((d.full_w, d.full_h), (4, 4), "the control decoded the 4x4 plane");
    let e = Viewport::finish_raw(small_raw(), 1, None, 0.0, &set_flag()).err().expect("a set flag stops it");
    assert!(is_cancelled(&e), "{e:#}");
}

/// Plan test 9, a non-raw: the decode is one call into the image crate, so the
/// flag is looked at once, after the header is read and before that call. The
/// PNG here is cut a byte into its pixel data: its header and size read fine and
/// decoding it fails, so with the flag clear the error is the decoder's, and with
/// the flag set it is `Cancelled` and the decoder was never asked.
#[test]
fn a_decode_of_an_image_stops_before_the_decode_when_the_flag_is_set() {
    let dir = scratch("image");
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let whole = dir.join("whole.png");
    std::fs::write(&whole, &png).unwrap();
    let idat = png.windows(4).position(|w| w == b"IDAT").expect("a PNG has pixel data");
    let cut = dir.join("cut.png");
    std::fs::write(&cut, &png[..idat + 5]).unwrap();

    let never = CancelFlag::default();
    assert!(Viewport::decode_rgb_image(&whole, 1, 16384, &never).is_ok(), "the whole PNG decodes");
    let e = Viewport::decode_rgb_image(&cut, 1, 16384, &never).err().expect("a cut PNG does not decode");
    assert!(!is_cancelled(&e), "with the flag clear the decoder's own error: {e:#}");

    for path in [&whole, &cut] {
        let e = Viewport::decode_rgb_image(path, 1, 16384, &set_flag()).err().expect("a set flag stops it");
        assert!(is_cancelled(&e), "{}: {e:#}", path.display());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 13: what is not a whole CR3 (an empty file, a head cut inside a box,
/// no `moov` or no `mdat`, a `moov` with no Canon description, a box larger than
/// the file or whose 64-bit size wraps) and the two shapes that make rawler 0.8
/// panic in `Bmff::new` (an `ftyp` box of 8 or 12 bytes, which it reads as 16; an
/// `mvhd` of version 2, which it asserts is 0) is an error from `decode_raw`,
/// never a panic out of it. The empty file and the head cut inside a box header
/// are answered by `decode_raw`'s own 16-byte header check, before the ranged
/// read starts; the readers' answer to them is held in `rawread`'s tests. The
/// size-0 and size-4 `ftyp` boxes are refused by the walk over the box headers.
#[test]
fn a_bad_cr3_is_an_error_from_the_ranged_read_and_not_a_panic() {
    let dir = scratch("bad-cr3");
    let ftyp = bmff_box(b"ftyp", 16, false);
    // The one box inside a `moov` that rawler needs to parse it (zeroed: version
    // 0): the BMFF of an MP4 or HEIF, with no Canon description.
    let mut mvhd = bmff_box(b"mvhd", 20, false);
    mvhd[8..].fill(0);
    let moov_of = |mvhd: &[u8]| [36u32.to_be_bytes().to_vec(), b"moov".to_vec(), mvhd.to_vec()].concat();
    let mut mvhd_v2 = mvhd.clone();
    mvhd_v2[8] = 2;
    // An `ftyp` box that says it is `size` bytes long and holds that much of a type and a brand.
    let short_ftyp = |size: u32| {
        let whole = [size.to_be_bytes().to_vec(), b"ftypcrx ".to_vec()].concat();
        whole[..(size as usize).clamp(8, 12)].to_vec()
    };
    let mdat = bmff_box(b"mdat", 100, false);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("cut inside a box header", ftyp[..7].to_vec()),
        ("no moov and no mdat", ftyp.clone()),
        ("no moov", [ftyp.clone(), mdat.clone()].concat()),
        ("a moov of junk", [ftyp.clone(), bmff_box(b"moov", 1000, false), mdat.clone()].concat()),
        ("an mdat header and nothing else", [ftyp.clone(), bmff_box(b"mdat", 0, true)].concat()),
        ("a moov with a header box and nothing else", [ftyp.clone(), moov_of(&mvhd), mdat.clone()].concat()),
        ("a box larger than the file", [ftyp.clone(), 1_000_000u32.to_be_bytes().to_vec(), b"moov".to_vec()].concat()),
        (
            "a 64-bit box size that wraps",
            [ftyp.clone(), 1u32.to_be_bytes().to_vec(), b"moov".to_vec(), (u64::MAX - 8).to_be_bytes().to_vec()].concat(),
        ),
        (
            "a 64-bit box size that lands the position at the top of the integers",
            [ftyp.clone(), 1u32.to_be_bytes().to_vec(), b"moov".to_vec(), (u64::MAX - 24).to_be_bytes().to_vec()].concat(),
        ),
        ("an ftyp box of 0 bytes", [short_ftyp(0), mdat.clone()].concat()),
        ("an ftyp box of 4 bytes", [short_ftyp(4), mdat.clone()].concat()),
        ("an ftyp box of 8 bytes", [short_ftyp(8), mdat.clone()].concat()),
        ("an ftyp box of 12 bytes", [short_ftyp(12), mdat.clone()].concat()),
        ("an mvhd box of version 2", [ftyp.clone(), moov_of(&mvhd_v2), mdat.clone()].concat()),
    ];
    assert_each_is_an_error_and_none_a_panic(&dir, "cr3", cases);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 13, the whole-file path: a TIFF-based raw (a CR2 or a DNG, either byte
/// order) that is only a header, or that makes rawler 0.8 panic (a Canon CR2 whose
/// maker note holds a camera-settings array of one value, of which
/// `get_lens_description` reads the 23rd), is read whole and handed to rawler inside
/// `decode_source`'s guard, and is an error from `decode_raw`, never a panic out of
/// it. (The CR3 shapes above stop in the ranged read, before that guard.)
#[test]
fn a_bad_tiff_based_raw_is_an_error_from_the_whole_file_read_and_not_a_panic() {
    let dir = scratch("bad-tiff");
    let mut cases: Vec<(String, Vec<u8>)> = vec![];
    for big in [false, true] {
        let order = if big { "MM" } else { "II" };
        let n16 = |v: u16| (if big { v.to_be_bytes() } else { v.to_le_bytes() }).to_vec();
        let n32 = |v: u32| (if big { v.to_be_bytes() } else { v.to_le_bytes() }).to_vec();
        let header = |ifd: u32| [order.as_bytes().to_vec(), n16(42), n32(ifd)].concat();
        let entry = |tag: u16, kind: u16, count: u32, value: u32| [n16(tag), n16(kind), n32(count), n32(value)].concat();
        let ifd = |entries: &[Vec<u8>]| [n16(entries.len() as u16), entries.concat(), n32(0)].concat();
        let mut add = |what: &str, bytes: Vec<u8>| cases.push((format!("{order}, {what}"), bytes));
        add("a header and nothing else", [header(8), vec![0; 4]].concat());
        // Offsets: the IFD at 8 ends at 50, the make and model to 70, the EXIF IFD to 88, the maker note to 106.
        let canon = [
            header(8),
            ifd(&[entry(0x010F, 2, 6, 50), entry(0x0110, 2, 13, 56), entry(0x8769, 4, 1, 70)]),
            b"Canon\0Canon EOS 5D\0\0".to_vec(),
            ifd(&[entry(0x927C, 7, 18, 88)]),
            ifd(&[entry(0x0001, 3, 1, 0)]),
        ];
        add("a Canon 5D whose camera settings are one value long", canon.concat());
    }
    assert_each_is_an_error_and_none_a_panic(&dir, "cr2", cases);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Plan test 13, on a real CR3: reading only the ranges a decode touches, in reads
/// of at most a chunk and not the whole file, then decoding those bytes, gives
/// what rawler's own mapped read gives: the pixels, and the white balance (as
/// bits), levels, areas, orientation and exif that rawler takes from the head and
/// the CTMD sample, not from the raw track, so a wrong CTMD range cannot pass on
/// its pixels. `decode_raw` agrees on both reads, also on a copy whose EXIF says
/// the photo is a portrait.
#[test]
fn a_ranged_decode_of_a_cr3_equals_the_mapped_decode() {
    let Some(path) = corpus_raw(true) else {
        eprintln!("{SKIP_CR3}");
        return;
    };
    eprintln!("CR3: {}", path.display());
    let never = CancelFlag::default();

    let mut file = Spy::new(File::open(&path).unwrap());
    let (bytes, read) = read_needed(&mut file, &never).expect("the ranged read");
    let file_len = std::fs::metadata(&path).unwrap().len();
    assert_eq!(bytes.len() as u64, file_len, "the buffer is the file's size, at the file's offsets");
    assert!(read < file_len, "the previews are left unread: {read} of {file_len} bytes");
    assert!(file.largest() <= CHUNK, "a read of {} bytes", file.largest());

    let ranged = RawSource::new_from_shared_vec(Arc::new(bytes));
    let params = RawDecodeParams::default();
    let dec = rawler::get_decoder(&ranged).expect("get_decoder (ranged)");
    let part = dec.raw_image(&ranged, &params, false).expect("raw_image (ranged)");
    let part_exif = dec.raw_metadata(&ranged, &params).expect("raw_metadata (ranged)").exif;
    let whole = RawSource::new(&path).unwrap();
    let dec = rawler::get_decoder(&whole).expect("get_decoder (whole)");
    let full = dec.raw_image(&whole, &params, false).expect("raw_image (whole)");
    let full_exif = dec.raw_metadata(&whole, &params).expect("raw_metadata (whole)").exif;
    assert!(part.pixels_u16() == full.pixels_u16(), "the ranged bytes decode to other pixels");
    assert_eq!(metadata_differences((&part, &part_exif), (&full, &full_exif)), Vec::<&str>::new());

    let mapped = Viewport::decode_raw(&path, None, &never, true).expect("decode_raw, mapped");
    let ranged = Viewport::decode_raw(&path, None, &never, false).expect("decode_raw, ranged");
    assert_same_decode(&mapped, &ranged);
    assert_a_turned_copy_decodes_alike(&path, "turned-cr3");
}

/// Plan test 13, a raw that is not a CR3 (a CR2 or a DNG on JW's drives): it is
/// read whole, front to back in chunks, and `decode_raw` gives what the mapped
/// read gives, also for a copy whose EXIF says the photo is a portrait.
#[test]
fn a_decode_of_a_non_cr3_raw_read_whole_equals_the_mapped_decode() {
    let Some(path) = corpus_raw(false) else {
        eprintln!("SKIP: no raw but a CR3 (set STORYLIGHT_TEST_RAW to a CR2 or DNG, or put one in crates/pipeline/live-tests)");
        return;
    };
    eprintln!("raw: {}", path.display());
    let never = CancelFlag::default();

    let mut file = Spy::new(File::open(&path).unwrap());
    let bytes = read_for_decode(&mut file, &never).expect("the whole-file read");
    let file_len = std::fs::metadata(&path).unwrap().len();
    assert_eq!(bytes.len() as u64, file_len);
    assert_eq!(file.total() as u64, file_len + 8, "every byte once, and the 8 that say what it is");
    assert!(file.largest() <= CHUNK, "a read of {} bytes", file.largest());

    let mapped = Viewport::decode_raw(&path, None, &never, true).expect("decode_raw, mapped");
    let whole = Viewport::decode_raw(&path, None, &never, false).expect("decode_raw, read whole");
    assert_same_decode(&mapped, &whole);
    assert_a_turned_copy_decodes_alike(&path, "turned-raw");
}

/// Plan test 9 on a real CR3, the stop points that need one: with the flag set,
/// a mapped read cannot stop and is cancelled once the decompress is over, before
/// the profile; the chunked decode reads nothing; and on bytes already read the
/// decode stops after the header and metadata, before the decompress.
#[test]
fn a_real_cr3_decode_stops_at_each_stop_point() {
    let Some(path) = corpus_raw(true) else {
        eprintln!("{SKIP_CR3}");
        return;
    };
    let never = CancelFlag::default();

    let e = Viewport::decode_raw(&path, None, &set_flag(), true).err().expect("a mapped decode, flag set");
    assert!(is_cancelled(&e), "mapped: {e:#}");
    let e = Viewport::decode_raw(&path, None, &set_flag(), false).err().expect("a chunked decode, flag set");
    assert!(is_cancelled(&e), "chunked: {e:#}");

    let mut file = Spy::new(File::open(&path).unwrap());
    let e = decode_reader(&mut file, &path, &set_flag()).err().expect("a flag set before the read");
    assert!(is_cancelled(&e), "{e:#}");
    assert_eq!(file.total(), 0, "a flag set before the read: nothing is read");

    let bytes = read_for_decode(&mut File::open(&path).unwrap(), &never).unwrap();
    let source = RawSource::new_from_shared_vec(Arc::new(bytes));
    let e = decode_source(&source, &set_flag()).err().expect("a flag set before the decompress");
    assert!(is_cancelled(&e), "{e:#}");
    decode_source(&source, &never).expect("the same bytes decode with the flag clear");
}

/// Plan test 10, on a real CR3: a flag set EARLY in the decompress (60 ms in, or
/// a third of the way in if that is sooner) stops it within a line (rawler's
/// `CancellationToken`, checked per decoded line), not at the end of the decode.
/// Timed against the same bytes decoded to the end: the decode must be back, with
/// `Cancelled`, in under a quarter of the full time. Without the patch it runs on
/// to the end. Only an early flag is promised: #533 Phase 0 measured a stretch in
/// the middle of the crx decompress with no check inside it (100-300 ms), so a
/// flag set mid-way can wait that long (docs/design/wanted-list-decodes.md §4).
#[test]
fn a_crx_decode_cancelled_early_returns_within_a_line() {
    let Some(path) = corpus_raw(true) else {
        eprintln!("{SKIP_CR3}");
        return;
    };
    let never = CancelFlag::default();
    let bytes = read_for_decode(&mut File::open(&path).unwrap(), &never).unwrap();
    let source = RawSource::new_from_shared_vec(Arc::new(bytes));

    // The decode run to the end, the quickest of three.
    let full = (0..3)
        .map(|_| {
            let t = std::time::Instant::now();
            decode_source(&source, &never).expect("the bytes decode with the flag clear");
            t.elapsed()
        })
        .min()
        .unwrap();
    if full < std::time::Duration::from_millis(100) {
        eprintln!("SKIP: a decode of {full:?} is too quick to stop part way and time");
        return;
    }

    let flag = CancelFlag::default();
    let (result, latency) = std::thread::scope(|s| {
        let decode = s.spawn(|| decode_source(&source, &flag));
        // 60 ms in, or a third of the way in if that is sooner (the `min`): the other tests of
        // this module decode at the same time, so `full` can be measured under load.
        std::thread::sleep((full / 3).min(std::time::Duration::from_millis(60)));
        let set_at = std::time::Instant::now();
        flag.set();
        let result = decode.join().expect("the decode thread does not panic");
        (result, set_at.elapsed())
    });
    eprintln!("cancel latency {latency:?}, of {full:?} for the whole decode");
    let e = result.err().expect("the flag was set during the decompress, but the decode ran to the end");
    assert!(is_cancelled(&e), "{e:#}");
    assert!(latency < full / 4, "the decode took {latency:?} to stop after the flag, of {full:?} in all");
}

/// Plan test 13, on a real CR3 that is spoiled: cut inside the head, inside the
/// raw track's sample, inside the CTMD sample, cut just after the head so that
/// the sample table points past the end of the file, and with the CTMD sample
/// zeroed (rawler 0.8 panics on that one). The copies are written to the temp
/// folder; the original is only read.
#[test]
fn a_spoiled_real_cr3_is_an_error_from_decode_raw_and_not_a_panic() {
    let Some(path) = corpus_raw(true) else {
        eprintln!("{SKIP_CR3}");
        return;
    };
    let original = std::fs::read(&path).unwrap();
    let head = mdat_data_start(&mut std::io::Cursor::new(&original)).unwrap() as usize;
    let bmff = Bmff::new(std::io::Cursor::new(&original[..head])).expect("the head of a real CR3 parses");
    let [(raw_at, raw_len), (ctmd_at, ctmd_len)] = sample_ranges(&bmff).unwrap()[..] else { panic!("a raw and a CTMD sample") };
    let (raw_at, raw_len, ctmd_at, ctmd_len) = (raw_at as usize, raw_len as usize, ctmd_at as usize, ctmd_len as usize);

    let mut zeroed = original.clone();
    zeroed[ctmd_at..ctmd_at + ctmd_len].fill(0);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("cut inside the head", original[..head / 2].to_vec()),
        ("cut inside the raw track's sample", original[..raw_at + raw_len / 2].to_vec()),
        ("cut inside the CTMD sample", original[..ctmd_at + ctmd_len / 2].to_vec()),
        ("cut just after the head", original[..head].to_vec()),
        ("a zeroed CTMD sample", zeroed),
    ];
    let dir = scratch("spoiled-cr3");
    assert_each_is_an_error_and_none_a_panic(&dir, "cr3", cases);
    let _ = std::fs::remove_dir_all(&dir);
}

/// #712, on the real frame (JW's go to keep a copy in the gitignored live-tests/: the R5's blended multiple exposure
/// _T1A1177.CR3; skips when it is absent): the camera wrote its data white-balanced, so the decode takes the balance out. Each
/// channel's median above black then stands in the ratios of a normal frame of the same scene (G/R 1.68 and G/B 2.70 on its
/// neighbour _T1A1176; the baked data read 1.01 and 1.11), and the clip points are the white level and red's, green's and
/// blue's, which sit lower than it.
#[test]
fn a_blended_multiple_exposure_decodes_with_the_sensors_own_channel_ratios() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("live-tests").join("_T1A1177.CR3");
    if !path.exists() {
        eprintln!("SKIP: no {}", path.display());
        return;
    }
    let d = Viewport::decode_raw(&path, None, &CancelFlag::default(), true).expect("decode");
    let black = d.uniform.black_range[0];
    // The median of each channel's sites above black, over a spread of the plane (every 13th row and column, so every colour is met).
    let pattern = d.pattern.expect("a plain 2x2 mosaic");
    let mut by_colour: [Vec<f32>; 3] = Default::default();
    let w = d.full_w as usize;
    let (x0, y0) = (d.crop[0], d.crop[1]);
    for y in (y0..y0 + d.crop[3] - 1).step_by(13) {
        for x in (x0..x0 + d.crop[2] - 1).step_by(13) {
            let c = pattern[y % 2][x % 2];
            let slot = match c {
                0 => 0,
                2 => 2,
                _ => 1,
            };
            by_colour[slot].push(d.bayer[y * w + x] as f32 - black);
        }
    }
    let median = |mut v: Vec<f32>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };
    let [r, g, b] = by_colour.map(median);
    let (gr, gb) = (g / r, g / b);
    assert!((1.4..2.0).contains(&gr), "G/R {gr}: the sensor's own ratio is about 1.7 (baked data reads 1.0)");
    assert!((2.2..3.2).contains(&gb), "G/B {gb}: the sensor's own ratio is about 2.7 (baked data reads 1.1)");
    // The clip points: the white level, then red's, green's and blue's.
    let [rw, gw, bw] = d.white;
    assert!(rw < gw && bw < rw, "red clips below green and blue below red: {rw} {gw} {bw}");
}

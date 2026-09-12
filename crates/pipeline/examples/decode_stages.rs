//! Where the time goes when a raw is opened, stage by stage, for the wanted-list
//! plan (docs/design/wanted-list-decodes.md, section 4): which stop points of a
//! cancellable decode are worth shipping first. A measurement tool, no product
//! code. Every path it is given is opened for reading only.
//!
//! One run takes a Canon CR3 through the stages `Viewport::decode_raw` and
//! `load_decoded` go through, each timed on its own (milliseconds):
//!
//! - 0  the whole file read with `FILE_FLAG_NO_BUFFERING` (the device's speed; cold only)
//! - 1  the whole file read into memory
//! - 2  the file read into memory in 10 MiB chunks (what the plan's read stop point does)
//! - 3  header and metadata: rawler's `get_decoder` + `raw_metadata`, on the bytes from 2
//! - 4  the CRX decompress: `raw_image` on the same decoder (4s: the same call
//!      with `dummy`, which skips the decompress, i.e. what is not the decompressor)
//! - E  `Viewport::decode_raw(path)` as the app calls it today, rawler mapping the file
//! - 5  EXIF orientation, as `decode_raw` reads it: open and map the file again,
//!      `get_decoder`, `raw_metadata` (the same four calls as `ingest::orientation_of`)
//! - 6  the profile: `dcp::read` of the camera's Adobe Standard and the blend for
//!      the shot's light (`from_dcp_for_light`); 6l is finding that file, which the
//!      app does once through its index and not per open
//! - S  stages 2 to 6 added up: reading the file and then decoding it, which is
//!      what a decode with a chunked read costs, against E where rawler maps the
//!      file and reads it as it decodes
//! - 2t the file read in 10 MiB reads, but only the bytes a decode touches (a
//!      different file from 2's): the head (everything before the first `mdat`'s
//!      data), the raw track's sample and the CTMD track's sample, found as
//!      rawler's CR3 decoder finds them. The embedded JPEG previews are not read.
//!      Decoding those bytes alone must give the pixels of decoding the whole
//!      file, and its white balance, levels, areas, orientation and exif
//!      (which rawler reads from the head and the CTMD sample, not from the
//!      raw track), or the run stops
//! - T  stages 2t, 3, 4, 5 and 6 added up: reading only the raw track, then
//!      decoding it, against S (the whole file) and E (rawler's own reads)
//! - 7  `Viewport::load_decoded` on a real viewport: upload (7a), demosaic (7b), mip chain (7c)
//! - 8  a 45 MP JPEG for comparison: read (8a), `decode_rgb_image` (8b, the file is
//!      cached by then, so pixels only), `load_decoded_image` (8c)
//!
//! Each run prints every stage's time, then the median, min .. max and share of
//! each stage over the runs (the share is of stages 2 to 7). Rates are MB/s,
//! 10^6 bytes a second.
//!
//! Cold and warm. Without `--unbuffered` a cold run uses four files this process
//! has not read (the whole-file read of 1, the staged read of 2 to 7, the
//! `decode_raw` of E and the ranged read of 2t, in that order on the command
//! line), so none of them is in the OS cache; the same files are then read again
//! at once for warm. With `--unbuffered` (for copies on a drive you may not read
//! in place) one file does all of it but 2t, which is not run: 0 to 2 bypass the
//! cache, so E still finds the file cold, and warm follows from E having read it.
//!
//! Usage:
//! `cargo run -p storylight-pipeline --example decode_stages -- [--label NAME]
//! [--unbuffered] [--runs 5] [--warmup CR3] [--warmup-jpeg JPG] CR3... [--jpeg JPG...]`

use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{anyhow, bail, ensure, Context, Result};
use rawler::decoders::RawDecodeParams;
use rawler::exif::Exif;
use rawler::formats::bmff::Bmff;
use rawler::rawsource::RawSource;
use rawler::RawImage;
use storylight_pipeline::{color, dcp, Viewport};

/// The plan's read size: 10 MiB.
const CHUNK: usize = 10 * 1024 * 1024;
/// What an unbuffered read's size, offset and address must be a multiple of
/// (the largest sector size in use).
const SECTOR: usize = 4096;
const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;

/// A file's bytes, `len` of them starting `off` into `buf` (an unbuffered read
/// needs a sector-aligned address, so they do not start at the front).
struct Loaded {
    buf: Vec<u8>,
    off: usize,
    len: usize,
}

impl Loaded {
    /// The bytes alone, moved to the front. A copy when `off` is not 0, so
    /// callers time the read before this.
    fn into_vec(mut self) -> Vec<u8> {
        self.buf.drain(..self.off);
        self.buf.truncate(self.len);
        self.buf
    }
}

fn open_for_read(path: &Path, unbuffered: bool) -> io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    if unbuffered {
        o.custom_flags(FILE_FLAG_NO_BUFFERING);
    }
    o.open(path)
}

/// The file in `chunk`-byte reads. `unbuffered` bypasses the OS cache: the
/// reads are whole sectors into a sector-aligned address, so `chunk` must be a
/// multiple of [`SECTOR`] and the last read asks for the sectors the file ends in.
fn read_in_chunks(path: &Path, chunk: usize, unbuffered: bool) -> io::Result<Loaded> {
    assert!(chunk > 0 && chunk % SECTOR == 0, "a chunk is whole sectors");
    let mut f = open_for_read(path, unbuffered)?;
    let len = f.metadata()?.len() as usize;
    let mut buf = vec![0u8; if unbuffered { len.div_ceil(SECTOR) * SECTOR + SECTOR } else { len }];
    let off = if unbuffered { buf.as_ptr().align_offset(SECTOR) } else { 0 };
    let mut done = 0;
    while done < len {
        let left = len - done;
        let want = if unbuffered { chunk.min(left.div_ceil(SECTOR) * SECTOR) } else { chunk.min(left) };
        let n = f.read(&mut buf[off + done..off + done + want])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        done += n;
    }
    Ok(Loaded { buf, off, len })
}

/// The whole file in one read.
fn read_whole(path: &Path, unbuffered: bool) -> io::Result<Loaded> {
    if unbuffered {
        let len = std::fs::metadata(path)?.len() as usize;
        read_in_chunks(path, len.div_ceil(SECTOR).max(1) * SECTOR, true)
    } else {
        let buf = std::fs::read(path)?;
        let len = buf.len();
        Ok(Loaded { buf, off: 0, len })
    }
}

/// Where the data of a BMFF file's first `mdat` starts, found by walking the
/// top-level boxes by their headers.
fn mdat_data_start<R: Read + Seek>(f: &mut R) -> Result<u64> {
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
/// in reads of at most `chunk` bytes.
fn read_ranges<R: Read + Seek>(f: &mut R, buf: &mut [u8], ranges: &[(u64, u64)], chunk: usize) -> io::Result<()> {
    for &(offset, len) in ranges {
        let Some(end) = offset.checked_add(len).filter(|e| *e <= buf.len() as u64) else {
            let msg = format!("the range {offset}+{len} is past the {} bytes of the buffer", buf.len());
            return Err(io::Error::new(io::ErrorKind::InvalidInput, msg));
        };
        f.seek(SeekFrom::Start(offset))?;
        let mut at = offset as usize;
        while at < end as usize {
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
fn sample_ranges(bmff: &Bmff) -> Result<Vec<(u64, u64)>> {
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

/// A CR3's file with only the bytes a decode touches read, at their own offsets
/// in a buffer the size of the file (the rest stays zero), in [`CHUNK`] reads:
/// the head, then the samples that rawler finds from it. Also how many bytes
/// were read.
fn read_needed(path: &Path) -> Result<(Loaded, u64)> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut buf = vec![0u8; len as usize];
    let head = mdat_data_start(&mut f)?;
    read_ranges(&mut f, &mut buf, &[(0, head)], CHUNK)?;
    let bmff = Bmff::new(Cursor::new(&buf[..head as usize])).map_err(rawler_err("bmff"))?;
    let samples = sample_ranges(&bmff)?;
    read_ranges(&mut f, &mut buf, &samples, CHUNK)?;
    let read = head + samples.iter().map(|s| s.1).sum::<u64>();
    Ok((Loaded { buf, off: 0, len: len as usize }, read))
}

/// The names of the fields, other than the pixels, in which two decodes of
/// one CR3 differ: the white balance, levels, areas, orientation and exif,
/// which rawler reads from the CTMD sample and the head, not from the raw track.
fn metadata_differences((a, a_exif): (&RawImage, &Exif), (b, b_exif): (&RawImage, &Exif)) -> Vec<&'static str> {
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

fn since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// MB (10^6 bytes) per second.
fn rate(len: usize, ms: f64) -> f64 {
    len as f64 / 1e6 / (ms / 1e3)
}

/// One pass's numbers, by stage id.
#[derive(Clone, Default)]
struct Times(Vec<(&'static str, f64)>);

impl Times {
    fn put(&mut self, id: &'static str, v: f64) {
        self.0.push((id, v));
    }
    fn get(&self, id: &str) -> Option<f64> {
        self.0.iter().find(|(i, _)| *i == id).map(|(_, v)| *v)
    }
}

struct Opts {
    label: String,
    unbuffered: bool,
    runs: usize,
    warmup: Option<PathBuf>,
    warmup_jpeg: Option<PathBuf>,
    raws: Vec<PathBuf>,
    jpegs: Vec<PathBuf>,
}

fn parse_args() -> Result<Opts> {
    let mut o = Opts {
        label: "run".into(),
        unbuffered: false,
        runs: 5,
        warmup: None,
        warmup_jpeg: None,
        raws: vec![],
        jpegs: vec![],
    };
    let mut args = std::env::args().skip(1);
    let mut jpeg = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--label" => o.label = args.next().context("--label needs a name")?,
            "--unbuffered" => o.unbuffered = true,
            "--runs" => o.runs = args.next().context("--runs needs a number")?.parse()?,
            "--warmup" => o.warmup = Some(args.next().context("--warmup needs a file")?.into()),
            "--warmup-jpeg" => o.warmup_jpeg = Some(args.next().context("--warmup-jpeg needs a file")?.into()),
            "--jpeg" => jpeg = true,
            _ if jpeg => o.jpegs.push(a.into()),
            _ => o.raws.push(a.into()),
        }
    }
    let per_run = if o.unbuffered { 1 } else { 4 };
    if o.raws.len() < o.runs * per_run {
        bail!(
            "{} runs{} need {} CR3 files that this process has not read; got {}",
            o.runs,
            if o.unbuffered { " (--unbuffered)" } else { "" },
            o.runs * per_run,
            o.raws.len()
        );
    }
    Ok(o)
}

/// A hidden window and a real `Viewport` on it, as the app makes them
/// (render_smoke and the pipeline's GPU tests do the same).
fn make_viewport(w: u32, h: u32) -> Result<Viewport> {
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, RegisterClassW, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    };
    extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: w!("StorylightDecodeStages"),
            ..Default::default()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("StorylightDecodeStages"),
            w!("decode_stages"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            w as i32,
            h as i32,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };
    Viewport::new(hwnd.0 as isize, w, h)
}

/// The files of one run: four, or the same file three times and no `ranged`
/// with `--unbuffered`.
struct Files {
    whole: PathBuf,
    staged: PathBuf,
    e2e: PathBuf,
    ranged: Option<PathBuf>,
}

struct Facts {
    whole: String,
    staged: String,
    mb: f64,
    e2e: String,
    e2e_mb: f64,
    /// The ranged file's name, its size and the bytes read of it, in MB.
    ranged: Option<(String, f64, f64)>,
    model: String,
    shape: String,
    orientation: Option<u16>,
    profile: String,
}

fn rawler_err<E: std::fmt::Debug>(what: &'static str) -> impl FnOnce(E) -> anyhow::Error {
    move |e| anyhow!("{what}: {e:?}")
}

/// One pass over one CR3, every stage timed.
fn run_raw(cold: bool, o: &Opts, f: &Files, vp: &mut Viewport) -> Result<(Times, Facts)> {
    let params = RawDecodeParams::default();
    let unbuffered = cold && o.unbuffered;
    let mut t = Times::default();

    if cold && !o.unbuffered {
        let t0 = Instant::now();
        let l = read_whole(&f.staged, true)?;
        let ms = since(t0);
        t.put("0", ms);
        t.put("0r", rate(l.len, ms));
    }

    let t0 = Instant::now();
    let l = read_whole(&f.whole, unbuffered)?;
    let ms = since(t0);
    t.put("1", ms);
    t.put("1r", rate(l.len, ms));
    drop(l);

    let t0 = Instant::now();
    let l = read_in_chunks(&f.staged, CHUNK, unbuffered)?;
    let ms = since(t0);
    t.put("2", ms);
    t.put("2r", rate(l.len, ms));
    let size = l.len;
    let src = RawSource::new_from_shared_vec(Arc::new(l.into_vec()));

    let t0 = Instant::now();
    let dec = rawler::get_decoder(&src).map_err(rawler_err("get_decoder"))?;
    let meta = dec.raw_metadata(&src, &params).map_err(rawler_err("raw_metadata"))?;
    t.put("3", since(t0));
    std::hint::black_box(&meta);

    let t0 = Instant::now();
    let raw = dec.raw_image(&src, &params, false).map_err(rawler_err("raw_image"))?;
    t.put("4", since(t0));
    let t0 = Instant::now();
    let setup = dec.raw_image(&src, &params, true).map_err(rawler_err("raw_image (dummy)"))?;
    t.put("4s", since(t0));
    drop(setup);

    let t0 = Instant::now();
    let decoded = Viewport::decode_raw(&f.e2e, None)?;
    t.put("E", since(t0));

    let mut ranged = None;
    if let Some(p) = &f.ranged {
        let t0 = Instant::now();
        let (l, read) = read_needed(p)?;
        t.put("2t", since(t0));
        // Untimed: the bytes read must be all the decode needs, for the pixels
        // and for what rawler reads from the head and the CTMD sample.
        let src = RawSource::new_from_shared_vec(Arc::new(l.into_vec()));
        let dec = rawler::get_decoder(&src).map_err(rawler_err("get_decoder (ranged)"))?;
        let part = dec.raw_image(&src, &params, false).map_err(rawler_err("raw_image (ranged)"))?;
        let part_exif = dec.raw_metadata(&src, &params).map_err(rawler_err("raw_metadata (ranged)"))?.exif;
        let whole = RawSource::new(p)?;
        let dec = rawler::get_decoder(&whole).map_err(rawler_err("get_decoder (ranged, whole)"))?;
        let full = dec.raw_image(&whole, &params, false).map_err(rawler_err("raw_image (ranged, whole)"))?;
        let full_exif = dec.raw_metadata(&whole, &params).map_err(rawler_err("raw_metadata (ranged, whole)"))?.exif;
        if part.pixels_u16() != full.pixels_u16() {
            bail!("{}: decoding the bytes read gives other pixels than decoding the whole file", p.display());
        }
        let other = metadata_differences((&part, &part_exif), (&full, &full_exif));
        if !other.is_empty() {
            bail!("{}: decoding the bytes read differs from decoding the whole file in {}", p.display(), other.join(", "));
        }
        ranged = Some((read as f64 / 1e6, std::fs::metadata(p)?.len() as f64 / 1e6));
    }

    let t0 = Instant::now();
    let orientation = {
        let rf = RawSource::new(&f.staged)?;
        let d = rawler::get_decoder(&rf).map_err(rawler_err("get_decoder (orientation)"))?;
        d.raw_metadata(&rf, &Default::default()).map_err(rawler_err("raw_metadata (orientation)"))?.exif.orientation
    };
    t.put("5", since(t0));

    let model = format!("{} {}", raw.clean_make, raw.clean_model);
    let t0 = Instant::now();
    let dcp_path = dcp::adobe_standard_direct(&model);
    t.put("6l", since(t0));
    let t0 = Instant::now();
    let chosen = dcp_path.as_ref().and_then(|p| {
        let d = dcp::read(p).ok()?;
        color::ColorProfile::from_dcp_for_light(&d, color::daylight_weight(&raw))
    });
    let prof = chosen.unwrap_or_else(|| color::camera_neutral(&raw));
    t.put("6", since(t0));
    t.put("S", ["2", "3", "4", "5", "6"].iter().filter_map(|id| t.get(id)).sum());
    if t.get("2t").is_some() {
        t.put("T", ["2t", "3", "4", "5", "6"].iter().filter_map(|id| t.get(id)).sum());
    }

    let t0 = Instant::now();
    let st = vp.load_decoded(&decoded)?;
    t.put("7", since(t0));
    t.put("7a", st.upload_ms as f64);
    t.put("7b", st.demosaic_ms as f64);
    t.put("7c", st.mipgen_ms as f64);

    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok((
        t,
        Facts {
            whole: name(&f.whole),
            staged: name(&f.staged),
            mb: size as f64 / 1e6,
            e2e: name(&f.e2e),
            e2e_mb: std::fs::metadata(&f.e2e)?.len() as f64 / 1e6,
            ranged: f.ranged.as_ref().zip(ranged).map(|(p, (read, mb))| (name(p), mb, read)),
            model,
            shape: format!("{}x{}", raw.width, raw.height),
            orientation,
            profile: prof.name,
        },
    ))
}

/// One pass over one JPEG: read, decode, convert and upload.
fn run_jpeg(cold: bool, o: &Opts, p: &Path, vp: &mut Viewport) -> Result<(Times, String)> {
    let unbuffered = cold && o.unbuffered;
    let mut t = Times::default();
    let t0 = Instant::now();
    let l = read_whole(p, unbuffered)?;
    let ms = since(t0);
    t.put("8a", ms);
    t.put("8r", rate(l.len, ms));
    drop(l);
    if unbuffered {
        // Not timed: the decode below reads the file through the cache.
        std::fs::read(p)?;
    }
    let t0 = Instant::now();
    let img = Viewport::decode_rgb_image(p, 1, vp.max_texture_side())?;
    t.put("8b", since(t0));
    let t0 = Instant::now();
    vp.load_decoded_image(&img)?;
    t.put("8c", since(t0));
    Ok((t, format!("{}x{}", img.full_w, img.full_h)))
}

/// (id, label, counts toward the total of stages 2 to 7). An id ending in `r`
/// is a rate in MB/s, `6l` and the sub-stages are shown but not counted.
const STAGES: &[(&str, &str, bool)] = &[
    ("0", "0  read whole file, unbuffered (the device)", false),
    ("0r", "     MB/s", false),
    ("1", "1  read whole file", false),
    ("1r", "     MB/s", false),
    ("2", "2  read in 10 MiB chunks", true),
    ("2r", "     MB/s", false),
    ("3", "3  header + metadata", true),
    ("4", "4  CRX decompress (raw_image)", true),
    ("4s", "4s   of which raw_image without the decompress", false),
    ("5", "5  EXIF orientation", true),
    ("6", "6  profile (DCP read + blend)", true),
    ("6l", "6l   finding the DCP file (once per launch in the app)", false),
    ("S", "S  stages 2 to 6 in a row (read, then decode)", false),
    ("7","7  demosaic + upload (load_decoded)", true),
    ("7a", "7a   texture upload", false),
    ("7b", "7b   demosaic", false),
    ("7c", "7c   mip chain", false),
    ("E", "E  decode_raw end to end, as today (file mapped)", false),
    ("2t", "2t read only what the decode touches (10 MiB reads)", false),
    ("T", "T  2t, then 3 to 6 (ranged read, then decode)", false),
    ("8a", "8a JPEG read", false),
    ("8r", "     MB/s", false),
    ("8b", "8b JPEG decode (decode_rgb_image)", false),
    ("8c", "8c JPEG convert + upload (load_decoded_image)", false),
];

struct Stat {
    n: usize,
    median: f64,
    min: f64,
    max: f64,
}

fn stat(runs: &[Times], id: &str) -> Option<Stat> {
    let mut v: Vec<f64> = runs.iter().filter_map(|r| r.get(id)).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    let median = if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
    Some(Stat { n, median, min: v[0], max: v[n - 1] })
}

fn num(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

/// One pass's numbers on a line, `id=value`, in the order they were taken.
fn dump(t: &Times) -> String {
    t.0.iter().map(|(id, v)| format!("{id}={}", num(*v))).collect::<Vec<_>>().join(" ")
}

fn summarize(title: &str, runs: &[Times]) {
    println!("\n{title}");
    println!("{:<54} {:>3} {:>9} {:>20} {:>7}", "stage (ms)", "n", "median", "min .. max", "share");
    let total: f64 = STAGES
        .iter()
        .filter(|s| s.2)
        .filter_map(|s| stat(runs, s.0))
        .map(|s| s.median)
        .sum();
    for (id, label, counted) in STAGES {
        let Some(s) = stat(runs, id) else { continue };
        let share = if *counted { format!("{:.0}%", 100.0 * s.median / total) } else { String::new() };
        println!(
            "{label:<54} {:>3} {:>9} {:>20} {share:>7}",
            s.n,
            num(s.median),
            format!("{} .. {}", num(s.min), num(s.max))
        );
    }
    println!("{:<54} {:>3} {:>9}", "total of stages 2 to 7 (sum of the medians)", "", num(total));
}

fn main() -> Result<()> {
    let o = parse_args()?;
    println!(
        "decode_stages [{}]: {} runs, {} cold reads, {} logical processors",
        o.label,
        o.runs,
        if o.unbuffered { "unbuffered" } else { "fresh-file" },
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0)
    );
    let mut vp = make_viewport(1280, 800)?;
    println!("gpu: {} (software: {})", vp.adapter_info, vp.is_software);
    if vp.is_software {
        bail!("a software adapter: the upload and demosaic times would not be a GPU's");
    }
    // The first load in a process pays one-time GPU costs the app pays once per
    // launch; load once, untimed, so the runs below are the steady state.
    if let Some(w) = &o.warmup {
        let d = Viewport::decode_raw(w, None)?;
        vp.load_decoded(&d)?;
    }
    if let Some(w) = &o.warmup_jpeg {
        let d = Viewport::decode_rgb_image(w, 1, vp.max_texture_side())?;
        vp.load_decoded_image(&d)?;
    }

    let (mut cold, mut warm, mut jcold, mut jwarm) = (vec![], vec![], vec![], vec![]);
    for i in 0..o.runs {
        let f = if o.unbuffered {
            Files { whole: o.raws[i].clone(), staged: o.raws[i].clone(), e2e: o.raws[i].clone(), ranged: None }
        } else {
            Files {
                whole: o.raws[4 * i].clone(),
                staged: o.raws[4 * i + 1].clone(),
                e2e: o.raws[4 * i + 2].clone(),
                ranged: Some(o.raws[4 * i + 3].clone()),
            }
        };
        let (c, facts) = run_raw(true, &o, &f, &mut vp)?;
        let (w, _) = run_raw(false, &o, &f, &mut vp)?;
        println!(
            "run {}: whole {}, staged {} {:.1} MB, decode_raw {} {:.1} MB, {} {}, orientation {:?}, profile {}",
            i + 1,
            facts.whole,
            facts.staged,
            facts.mb,
            facts.e2e,
            facts.e2e_mb,
            facts.model,
            facts.shape,
            facts.orientation,
            facts.profile,
        );
        if let Some((name, mb, read)) = &facts.ranged {
            println!("  ranged {name} {mb:.1} MB, {read:.1} MB of it read");
        }
        println!("  cold: {}", dump(&c));
        println!("  warm: {}", dump(&w));
        cold.push(c);
        warm.push(w);

        let jpeg = if o.unbuffered { o.jpegs.get(i % o.jpegs.len().max(1)) } else { o.jpegs.get(i) };
        if let Some(p) = jpeg {
            let (c, dims) = run_jpeg(true, &o, p, &mut vp)?;
            let (w, _) = run_jpeg(false, &o, p, &mut vp)?;
            println!("run {}: JPEG {} {dims}", i + 1, p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            println!("  cold: {}", dump(&c));
            println!("  warm: {}", dump(&w));
            jcold.push(c);
            jwarm.push(w);
        }
    }

    summarize(&format!("[{}] COLD", o.label), &[cold, jcold].concat());
    summarize(&format!("[{}] WARM", o.label), &[warm, jwarm].concat());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The chunked reader hands back the file, byte for byte, in both modes and
    /// at the sizes where a boundary goes wrong: empty, shorter than a chunk,
    /// exactly a chunk, one byte short of two, and a size that is no multiple
    /// of a chunk or a sector.
    #[test]
    fn chunked_reads_return_the_file_whole_in_both_modes() {
        let dir = std::env::temp_dir().join(format!("decode_stages_chunked_reads_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let chunk = 1 << 20;
        for len in [0usize, 100, chunk, 2 * chunk - 1, 3 * chunk + 123] {
            let bytes: Vec<u8> = (0..len).map(|i| (i.wrapping_mul(31) ^ (i >> 8)) as u8).collect();
            let p = dir.join(format!("f{len}.bin"));
            std::fs::write(&p, &bytes).unwrap();
            for unbuffered in [false, true] {
                let got = read_in_chunks(&p, chunk, unbuffered).unwrap().into_vec();
                assert!(got == bytes, "{len} bytes in chunks, unbuffered {unbuffered}: got {} bytes, or other bytes", got.len());
                let got = read_whole(&p, unbuffered).unwrap().into_vec();
                assert!(got == bytes, "{len} bytes in one read, unbuffered {unbuffered}: got {} bytes, or other bytes", got.len());
            }
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A box: its size and type, then `body` bytes (the 64-bit size form when `wide`).
    fn bmff_box(typ: &[u8; 4], body: usize, wide: bool) -> Vec<u8> {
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

    /// The data of the first `mdat` starts after every box before it and after
    /// its own header, whichever size form that header has; no `mdat`, or a box
    /// too small to hold its own header, is an error rather than a loop.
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
        let mut stuck = bmff_box(b"ftyp", 16, false);
        stuck.extend([0, 0, 0, 1, b'f', b'r', b'e', b'e', 0, 0, 0, 0, 0, 0, 0, 0]);
        stuck.extend(bmff_box(b"mdat", 10, false));
        assert!(mdat_data_start(&mut Cursor::new(&stuck)).is_err(), "a box of size 0 that never moves on");
    }

    /// Only the given ranges are read, each at its own offset and none in a
    /// read larger than `chunk` (the plan's cancel granularity); a range past
    /// the end of the buffer is an error.
    #[test]
    fn ranges_are_read_in_chunks_and_nothing_else_is() {
        struct Spy<R> {
            inner: R,
            largest: usize,
        }
        impl<R: Read> Read for Spy<R> {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                self.largest = self.largest.max(out.len());
                self.inner.read(out)
            }
        }
        impl<R: Seek> Seek for Spy<R> {
            fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
                self.inner.seek(to)
            }
        }
        let bytes: Vec<u8> = (0..10_000usize).map(|i| (i % 251 + 1) as u8).collect();
        let ranges = [(0u64, 100u64), (2_000, 3_001), (9_990, 10)];
        let mut f = Spy { inner: Cursor::new(bytes.clone()), largest: 0 };
        let mut buf = vec![0u8; bytes.len()];
        read_ranges(&mut f, &mut buf, &ranges, 1_000).unwrap();
        for (i, b) in buf.iter().enumerate() {
            let wanted = ranges.iter().any(|&(o, n)| (o..o + n).contains(&(i as u64)));
            assert_eq!(*b, if wanted { bytes[i] } else { 0 }, "byte {i}");
        }
        assert!(f.largest <= 1_000, "a read of {} bytes", f.largest);
        let mut f = Cursor::new(bytes);
        assert!(read_ranges(&mut f, &mut buf, &[(9_990, 11)], 1_000).is_err(), "a range past the end");
    }

    /// What is not a whole CR3 (empty, cut inside a box header, no `moov`, a
    /// `moov` of junk, a `moov` that is only a header box, an `mdat` header and
    /// nothing else, a box that claims more than the file holds, a 64-bit box
    /// size that wraps the position or lands within 8 of the top of the integers) is an
    /// error from the ranged read: none of these inputs panics.
    #[test]
    fn a_file_that_is_not_a_whole_cr3_is_an_error_from_the_ranged_read_and_not_a_panic() {
        let dir = std::env::temp_dir().join(format!("decode_stages_not_a_cr3_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ftyp = bmff_box(b"ftyp", 16, false);
        // The one box inside a `moov` that rawler needs to parse it (zeroed:
        // it asserts the version is 0): the BMFF of an MP4 or HEIF, with no
        // Canon description.
        let mut mvhd = bmff_box(b"mvhd", 20, false);
        mvhd[8..].fill(0);
        let mut moov = 36u32.to_be_bytes().to_vec();
        moov.extend(b"moov");
        moov.extend(mvhd);
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("empty", vec![]),
            ("cut inside a box header", ftyp[..7].to_vec()),
            ("no moov and no mdat", ftyp.clone()),
            ("no moov", [ftyp.clone(), bmff_box(b"mdat", 100, false)].concat()),
            ("a moov of junk", [ftyp.clone(), bmff_box(b"moov", 1000, false), bmff_box(b"mdat", 100, false)].concat()),
            ("an mdat header and nothing else", [ftyp.clone(), bmff_box(b"mdat", 0, true)].concat()),
            ("a moov with a header box and nothing else", [ftyp.clone(), moov, bmff_box(b"mdat", 100, false)].concat()),
            ("a box larger than the file", [ftyp.clone(), 1_000_000u32.to_be_bytes().to_vec(), b"moov".to_vec()].concat()),
            (
                "a 64-bit box size that wraps",
                [ftyp.clone(), 1u32.to_be_bytes().to_vec(), b"moov".to_vec(), (u64::MAX - 8).to_be_bytes().to_vec()].concat(),
            ),
            (
                "a 64-bit box size that lands the position at the top of the integers",
                [ftyp.clone(), 1u32.to_be_bytes().to_vec(), b"moov".to_vec(), (u64::MAX - 24).to_be_bytes().to_vec()].concat(),
            ),
        ];
        for (name, bytes) in cases {
            let p = dir.join(format!("{}.cr3", name.replace(' ', "_")));
            std::fs::write(&p, &bytes).unwrap();
            match std::panic::catch_unwind(|| read_needed(&p).map(|_| ())) {
                Ok(Err(_)) => {}
                Ok(Ok(())) => panic!("{name}: read as if it were a CR3"),
                Err(_) => panic!("{name}: the ranged read panicked"),
            }
        }
        std::fs::remove_dir_all(&dir).ok();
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
}

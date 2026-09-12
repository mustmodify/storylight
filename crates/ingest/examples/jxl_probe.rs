//! SPIKE (uncommitted): can jxl-oxide, the JPEG XL decoder rawler already depends on, decode the
//! tiles of a Lightroom HDR/merge DNG (DNG 1.7: Compression 52546, SampleFormat 3, 16-bit
//! half-float, LinearRaw, 3 samples per pixel)?
//!
//! Read-only on the DNG (opened with File::open and only read). Writes PNGs only under `--out`.
//!
//! Usage: cargo run -j 2 -p storylight-ingest --example jxl_probe --release -- <file.dng>
//!        [--all] [--out <dir>] [tile index ...]

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

use jxl_oxide::{JxlImage, JxlThreadPool};
use rayon::prelude::*;

type Res<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

// ------------------------------------------------------------------ plain TIFF reading

fn rd_u16(le: bool, b: &[u8]) -> u16 {
    let a = [b[0], b[1]];
    if le { u16::from_le_bytes(a) } else { u16::from_be_bytes(a) }
}
fn rd_u32(le: bool, b: &[u8]) -> u32 {
    let a = [b[0], b[1], b[2], b[3]];
    if le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) }
}
fn rd_u64(le: bool, b: &[u8]) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[..8]);
    if le { u64::from_le_bytes(a) } else { u64::from_be_bytes(a) }
}

#[derive(Clone, Debug)]
struct Entry {
    tag: u16,
    typ: u16,
    count: u32,
    field: [u8; 4],
}

struct Ifd {
    path: String,
    offset: u64,
    entries: Vec<Entry>,
}

impl Ifd {
    fn get(&self, tag: u16) -> Option<Entry> {
        self.entries.iter().find(|e| e.tag == tag).cloned()
    }
}

struct Tiff {
    f: File,
    le: bool,
    first_ifd: u64,
}

fn tsize(t: u16) -> usize {
    match t {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => 1,
    }
}

fn tname(t: u16) -> &'static str {
    match t {
        1 => "BYTE",
        2 => "ASCII",
        3 => "SHORT",
        4 => "LONG",
        5 => "RATIONAL",
        6 => "SBYTE",
        7 => "UNDEF",
        8 => "SSHORT",
        9 => "SLONG",
        10 => "SRATIONAL",
        11 => "FLOAT",
        12 => "DOUBLE",
        13 => "IFD",
        16 => "LONG8",
        17 => "SLONG8",
        18 => "IFD8",
        _ => "?",
    }
}

fn tag_name(t: u16) -> &'static str {
    match t {
        254 => "NewSubfileType",
        256 => "ImageWidth",
        257 => "ImageLength",
        258 => "BitsPerSample",
        259 => "Compression",
        262 => "PhotometricInterpretation",
        270 => "ImageDescription",
        271 => "Make",
        272 => "Model",
        273 => "StripOffsets",
        274 => "Orientation",
        277 => "SamplesPerPixel",
        278 => "RowsPerStrip",
        279 => "StripByteCounts",
        284 => "PlanarConfiguration",
        305 => "Software",
        306 => "DateTime",
        317 => "Predictor",
        322 => "TileWidth",
        323 => "TileLength",
        324 => "TileOffsets",
        325 => "TileByteCounts",
        330 => "SubIFDs",
        339 => "SampleFormat",
        530 => "YCbCrSubSampling",
        700 => "XMP",
        33421 => "CFARepeatPatternDim",
        33422 => "CFAPattern",
        34665 => "ExifIFD",
        34675 => "ICCProfile",
        34853 => "GPSInfo",
        50706 => "DNGVersion",
        50707 => "DNGBackwardVersion",
        50708 => "UniqueCameraModel",
        50710 => "CFAPlaneColor",
        50711 => "CFALayout",
        50712 => "LinearizationTable",
        50713 => "BlackLevelRepeatDim",
        50714 => "BlackLevel",
        50717 => "WhiteLevel",
        50718 => "DefaultScale",
        50719 => "DefaultCropOrigin",
        50720 => "DefaultCropSize",
        50721 => "ColorMatrix1",
        50722 => "ColorMatrix2",
        50723 => "CameraCalibration1",
        50724 => "CameraCalibration2",
        50727 => "AnalogBalance",
        50728 => "AsShotNeutral",
        50729 => "AsShotWhiteXY",
        50730 => "BaselineExposure",
        50731 => "BaselineNoise",
        50732 => "BaselineSharpness",
        50734 => "LinearResponseLimit",
        50740 => "DNGPrivateData",
        50778 => "CalibrationIlluminant1",
        50779 => "CalibrationIlluminant2",
        50780 => "BestQualityScale",
        50781 => "RawDataUniqueID",
        50829 => "ActiveArea",
        50879 => "ColorimetricReference",
        50935 => "NoiseReductionApplied",
        50936 => "ProfileName",
        50937 => "ProfileHueSatMapDims",
        50938 => "ProfileHueSatMapData1",
        50939 => "ProfileHueSatMapData2",
        50940 => "ProfileToneCurve",
        50941 => "ProfileEmbedPolicy",
        50942 => "ProfileCopyright",
        50964 => "ForwardMatrix1",
        50965 => "ForwardMatrix2",
        50970 => "PreviewColorSpace",
        50972 => "RawImageDigest",
        50974 => "SubTileBlockSize",
        50975 => "RowInterleaveFactor",
        50981 => "ProfileLookTableDims",
        50982 => "ProfileLookTableData",
        51008 => "OpcodeList1",
        51009 => "OpcodeList2",
        51022 => "OpcodeList3",
        51041 => "NoiseProfile",
        51107 => "ProfileHueSatMapEncoding",
        51108 => "ProfileLookTableEncoding",
        51109 => "BaselineExposureOffset",
        51110 => "DefaultBlackRender",
        51111 => "NewRawImageDigest",
        51112 => "RawToPreviewGain",
        51125 => "DefaultUserCrop",
        52525 => "ProfileGainTableMap",
        52547 => "ColumnInterleaveFactor",
        // DNG 1.7 JPEG XL tags, named from memory of the spec: confirm against the spec text.
        52553 => "JXLDistance(?)",
        52554 => "JXLEffort(?)",
        52555 => "JXLDecodeSpeed(?)",
        _ => "",
    }
}

fn opcode_name(id: u32) -> &'static str {
    match id {
        1 => "WarpRectilinear",
        2 => "WarpFisheye",
        3 => "FixVignetteRadial",
        4 => "FixBadPixelsConstant",
        5 => "FixBadPixelsList",
        6 => "TrimBounds",
        7 => "MapTable",
        8 => "MapPolynomial",
        9 => "GainMap",
        10 => "DeltaPerRow",
        11 => "DeltaPerColumn",
        12 => "ScalePerRow",
        13 => "ScalePerColumn",
        14 => "WarpRectilinear2",
        _ => "?",
    }
}

impl Tiff {
    fn open(path: &Path) -> Res<Tiff> {
        let mut f = File::open(path)?; // read-only
        let mut h = [0u8; 8];
        f.read_exact(&mut h)?;
        let le = match &h[0..2] {
            b"II" => true,
            b"MM" => false,
            _ => return Err("not a TIFF".into()),
        };
        let magic = rd_u16(le, &h[2..4]);
        if magic != 42 {
            return Err(format!("TIFF magic {magic} (BigTIFF is not handled)").into());
        }
        Ok(Tiff { f, le, first_ifd: rd_u32(le, &h[4..8]) as u64 })
    }

    fn read_at(&mut self, off: u64, len: usize) -> Res<Vec<u8>> {
        self.f.seek(SeekFrom::Start(off))?;
        let mut v = vec![0u8; len];
        self.f.read_exact(&mut v)?;
        Ok(v)
    }

    fn read_ifd(&mut self, off: u64, path: &str) -> Res<(Ifd, u32)> {
        let nb = self.read_at(off, 2)?;
        let n = rd_u16(self.le, &nb) as usize;
        let raw = self.read_at(off + 2, n * 12 + 4)?;
        let mut entries = Vec::with_capacity(n);
        for i in 0..n {
            let b = &raw[i * 12..i * 12 + 12];
            entries.push(Entry {
                tag: rd_u16(self.le, &b[0..2]),
                typ: rd_u16(self.le, &b[2..4]),
                count: rd_u32(self.le, &b[4..8]),
                field: [b[8], b[9], b[10], b[11]],
            });
        }
        let next = rd_u32(self.le, &raw[n * 12..n * 12 + 4]);
        Ok((Ifd { path: path.to_string(), offset: off, entries }, next))
    }

    /// The first `max_bytes` of an entry's value.
    fn payload_n(&mut self, e: &Entry, max_bytes: usize) -> Res<Vec<u8>> {
        let total = tsize(e.typ) * e.count as usize;
        let len = total.min(max_bytes);
        if total <= 4 {
            Ok(e.field[..len].to_vec())
        } else {
            let off = rd_u32(self.le, &e.field) as u64;
            self.read_at(off, len)
        }
    }

    fn uints(&mut self, e: &Entry) -> Res<Vec<u64>> {
        let p = self.payload_n(e, usize::MAX / 2)?;
        let le = self.le;
        Ok(match e.typ {
            1 | 7 | 6 => p.iter().map(|&b| b as u64).collect(),
            3 | 8 => p.chunks_exact(2).map(|c| rd_u16(le, c) as u64).collect(),
            4 | 9 | 13 => p.chunks_exact(4).map(|c| rd_u32(le, c) as u64).collect(),
            16 | 17 | 18 => p.chunks_exact(8).map(|c| rd_u64(le, c)).collect(),
            _ => vec![],
        })
    }

    fn floats(&mut self, e: &Entry, max_values: usize) -> Res<Vec<f64>> {
        let p = self.payload_n(e, max_values * tsize(e.typ))?;
        let le = self.le;
        Ok(match e.typ {
            1 | 7 => p.iter().map(|&b| b as f64).collect(),
            6 => p.iter().map(|&b| b as i8 as f64).collect(),
            3 => p.chunks_exact(2).map(|c| rd_u16(le, c) as f64).collect(),
            8 => p.chunks_exact(2).map(|c| rd_u16(le, c) as i16 as f64).collect(),
            4 | 13 => p.chunks_exact(4).map(|c| rd_u32(le, c) as f64).collect(),
            9 => p.chunks_exact(4).map(|c| rd_u32(le, c) as i32 as f64).collect(),
            16 | 18 => p.chunks_exact(8).map(|c| rd_u64(le, c) as f64).collect(),
            17 => p.chunks_exact(8).map(|c| rd_u64(le, c) as i64 as f64).collect(),
            5 => p.chunks_exact(8).map(|c| rd_u32(le, &c[0..4]) as f64 / rd_u32(le, &c[4..8]).max(1) as f64).collect(),
            10 => p
                .chunks_exact(8)
                .map(|c| rd_u32(le, &c[0..4]) as i32 as f64 / (rd_u32(le, &c[4..8]) as i32).max(1) as f64)
                .collect(),
            11 => p.chunks_exact(4).map(|c| f32::from_bits(rd_u32(le, c)) as f64).collect(),
            12 => p.chunks_exact(8).map(|c| f64::from_bits(rd_u64(le, c))).collect(),
            _ => vec![],
        })
    }

    fn walk(&mut self, off: u64, path: String, out: &mut Vec<Ifd>, seen: &mut HashSet<u64>) -> Res<()> {
        if off == 0 || !seen.insert(off) {
            return Ok(());
        }
        let (ifd, next) = self.read_ifd(off, &path)?;
        let subs: Vec<u64> = match ifd.get(330) {
            Some(e) => self.uints(&e)?,
            None => vec![],
        };
        let exif = ifd.get(34665).map(|e| rd_u32(self.le, &e.field) as u64);
        out.push(ifd);
        for (i, s) in subs.iter().enumerate() {
            self.walk(*s, format!("{path}/Sub{i}"), out, seen)?;
        }
        if let Some(x) = exif {
            self.walk(x, format!("{path}/Exif"), out, seen)?;
        }
        if next != 0 {
            self.walk(next as u64, format!("{path}>next"), out, seen)?;
        }
        Ok(())
    }

    fn first(&mut self, ifd: &Ifd, tag: u16) -> Option<u64> {
        let e = ifd.get(tag)?;
        self.uints(&e).ok()?.first().copied()
    }

    fn show(&mut self, e: &Entry) -> String {
        let name = tag_name(e.tag);
        let head = format!("{:>6} {:<26} {:<9} x{:<6}", e.tag, name, tname(e.typ), e.count);
        let val = match e.typ {
            2 => {
                let p = self.payload_n(e, 100).unwrap_or_default();
                let s = String::from_utf8_lossy(&p).trim_end_matches('\0').replace('\n', " ");
                format!("{s:?}")
            }
            1 | 7 if e.count > 16 => {
                let p = self.payload_n(e, 16).unwrap_or_default();
                format!("{} ... ({} bytes)", p.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "), e.count)
            }
            1 | 7 => {
                let p = self.payload_n(e, 16).unwrap_or_default();
                p.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
            }
            _ => {
                let v = self.floats(e, 12).unwrap_or_default();
                let mut s = v.iter().map(|x| if x.fract() == 0.0 && x.abs() < 1e12 { format!("{}", *x as i64) } else { format!("{x:.6}") }).collect::<Vec<_>>().join(", ");
                if e.count as usize > v.len() {
                    s.push_str(", ...");
                }
                s
            }
        };
        format!("{head} {val}")
    }

    /// The OpcodeList payload (always big-endian whatever the TIFF byte order).
    fn opcodes(&mut self, e: &Entry) -> Vec<String> {
        let p = match self.payload_n(e, 1 << 24) {
            Ok(p) => p,
            Err(_) => return vec![],
        };
        if p.len() < 4 {
            return vec![];
        }
        let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        let n = be(&p[0..4]);
        let mut pos = 4;
        let mut out = vec![];
        for _ in 0..n {
            if pos + 16 > p.len() {
                out.push("(truncated)".into());
                break;
            }
            let (id, ver, flags, nb) = (be(&p[pos..]), be(&p[pos + 4..]), be(&p[pos + 8..]), be(&p[pos + 12..]) as usize);
            out.push(format!("opcode {id} {} (dng ver {ver:#x}, flags {flags:#x}, {nb} param bytes)", opcode_name(id)));
            pos += 16 + nb;
        }
        out
    }
}

// ------------------------------------------------------------------ colour helpers

fn srgb_to_lin(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
fn lin_to_srgb(l: f32) -> f32 {
    let l = l.clamp(0.0, 1.0);
    if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
}
fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn pearson(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        sab += (x - ma) * (y - mb);
        saa += (x - ma) * (x - ma);
        sbb += (y - mb) * (y - mb);
    }
    sab / (saa.sqrt() * sbb.sqrt()).max(1e-300)
}

fn ranks(v: &[f64]) -> Vec<f64> {
    let mut idx: Vec<usize> = (0..v.len()).collect();
    idx.sort_by(|&i, &j| v[i].partial_cmp(&v[j]).unwrap_or(std::cmp::Ordering::Equal));
    let mut r = vec![0.0; v.len()];
    for (rank, &i) in idx.iter().enumerate() {
        r[i] = rank as f64;
    }
    r
}

fn spearman(a: &[f64], b: &[f64]) -> f64 {
    pearson(&ranks(a), &ranks(b))
}

/// Is `v` exactly a binary16 value (normal range only)?
fn is_f16_exact(v: f32) -> bool {
    if v == 0.0 {
        return true;
    }
    if !v.is_finite() {
        return false;
    }
    let b = v.to_bits();
    let exp = ((b >> 23) & 0xff) as i32 - 127;
    (b & 0x1fff) == 0 && (-14..=15).contains(&exp)
}

// ------------------------------------------------------------------ per-channel statistics

#[derive(Clone)]
struct ChStats {
    n: u64,
    min: f32,
    max: f32,
    sum: f64,
    gt1: u64,
    gt2: u64,
    gt4: u64,
    lt0: u64,
    nan: u64,
    f16exact: u64,
    samples: Vec<f32>,
}

impl ChStats {
    fn new() -> Self {
        ChStats { n: 0, min: f32::INFINITY, max: f32::NEG_INFINITY, sum: 0.0, gt1: 0, gt2: 0, gt4: 0, lt0: 0, nan: 0, f16exact: 0, samples: vec![] }
    }
    fn add(&mut self, v: f32) {
        self.n += 1;
        if v.is_nan() {
            self.nan += 1;
            return;
        }
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.sum += v as f64;
        self.gt1 += (v > 1.0) as u64;
        self.gt2 += (v > 2.0) as u64;
        self.gt4 += (v > 4.0) as u64;
        self.lt0 += (v < 0.0) as u64;
        self.f16exact += is_f16_exact(v) as u64;
        if self.n % 61 == 0 {
            self.samples.push(v);
        }
    }
    fn merge(&mut self, o: &ChStats) {
        self.n += o.n;
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
        self.sum += o.sum;
        self.gt1 += o.gt1;
        self.gt2 += o.gt2;
        self.gt4 += o.gt4;
        self.lt0 += o.lt0;
        self.nan += o.nan;
        self.f16exact += o.f16exact;
        self.samples.extend_from_slice(&o.samples);
    }
    fn pct(&mut self, q: f64) -> f32 {
        if self.samples.is_empty() {
            return f32::NAN;
        }
        self.samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let i = ((self.samples.len() - 1) as f64 * q).round() as usize;
        self.samples[i]
    }
    fn line(&mut self, name: &str) -> String {
        let n = self.n.max(1) as f64;
        let (p1, p50, p99, p999) = (self.pct(0.01), self.pct(0.5), self.pct(0.99), self.pct(0.999));
        format!(
            "{name}: n={} min={:.6} max={:.4} mean={:.6} p1={:.5} p50={:.5} p99={:.5} p99.9={:.4} | <0: {} ({:.3}%) >1: {} ({:.3}%) >2: {} >4: {} NaN: {} | exact-f16: {:.2}%",
            self.n,
            self.min,
            self.max,
            self.sum / n,
            p1,
            p50,
            p99,
            p999,
            self.lt0,
            100.0 * self.lt0 as f64 / n,
            self.gt1,
            100.0 * self.gt1 as f64 / n,
            self.gt2,
            self.gt4,
            self.nan,
            100.0 * self.f16exact as f64 / n
        )
    }
}

// ------------------------------------------------------------------ the tile decode

struct Geom {
    w: usize,
    h: usize,
    tw: usize,
    tl: usize,
    across: usize,
    down: usize,
}

impl Geom {
    fn rc(&self, idx: usize) -> (usize, usize) {
        (idx % self.across, idx / self.across)
    }
}

struct TileOut {
    idx: usize,
    x0: usize,
    y0: usize,
    dw: usize,
    dh: usize,
    ch: usize,
    bytes: usize,
    head: Vec<u8>,
    decode_s: f64,
    stats: Vec<ChStats>,
    mean_lin_luma: f64,
    /// (cell x0, cell y0, cells wide, cells high, sums per cell, pixel count per cell)
    cells: (usize, usize, usize, usize, Vec<[f64; 3]>, Vec<u32>),
    pix: Option<Vec<f32>>,
    notes: Vec<String>,
}

const CELL: usize = 8;

static WIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Ask jxl-oxide for linear sRGB primaries instead of the codestream's declared encoding (skips its gamut map and clip).
static LIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn describe(img: &JxlImage, r: &jxl_oxide::Render) -> Vec<String> {
    let h = img.image_header();
    let m = &h.metadata;
    let mut l = vec![];
    l.push(format!("codestream size {}x{}  orientation {}", h.size.width, h.size.height, m.orientation));
    l.push(format!("metadata.bit_depth = {:?}   modular_16bit_buffers = {}", m.bit_depth, m.modular_16bit_buffers));
    l.push(format!("xyb_encoded = {}", m.xyb_encoded));
    l.push(format!("colour_encoding = {:?}", m.colour_encoding));
    l.push(format!("tone_mapping = {:?}", m.tone_mapping));
    l.push(format!("extra channels in codestream: {} {:?}", m.ec_info.len(), m.ec_info));
    l.push(format!(
        "pixel_format() = {:?}   hdr_type = {:?}   original_icc = {:?} bytes   rendered_icc = {} bytes   rendered_cicp = {:?}",
        img.pixel_format(),
        img.hdr_type(),
        img.original_icc().map(|i| i.len()),
        img.rendered_icc().len(),
        img.rendered_cicp()
    ));
    l.push(format!("keyframes loaded = {}   frames loaded = {}", img.num_loaded_keyframes(), img.num_loaded_frames()));
    if let Some(fh) = img.frame_header(0) {
        l.push(format!(
            "frame 0: type {:?} encoding {:?} do_ycbcr {} upsampling {} passes {} size {}x{} group_size_shift {} bit_depth {:?} flags {:?}",
            fh.frame_type, fh.encoding, fh.do_ycbcr, fh.upsampling, fh.passes.num_passes, fh.width, fh.height, fh.group_size_shift, fh.bit_depth, fh.flags
        ));
        l.push(format!("frame 0 restoration filter: {:?}", fh.restoration_filter));
    }
    let kinds: Vec<&str> = r.color_channels().iter().map(|b| if b.as_float().is_some() { "f32 grid" } else { "integer grid (i16/i32)" }).collect();
    l.push(format!("render(): colour channel buffers = {kinds:?}; extra channels = {}", r.extra_channels().0.len()));
    l
}

fn analyze_tile(path: &Path, offs: &[u64], cnts: &[u64], geom: &Geom, idx: usize, keep_pix: bool, describe_it: bool, single_thread: bool) -> Res<TileOut> {
    let (col, row) = geom.rc(idx);
    let (x0, y0) = (col * geom.tw, row * geom.tl);
    // Read exactly this tile's bytes (read-only).
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(offs[idx]))?;
    let mut bytes = vec![0u8; cnts[idx] as usize];
    f.read_exact(&mut bytes)?;

    let t = Instant::now();
    let mut b = JxlImage::builder();
    if single_thread {
        b = b.pool(JxlThreadPool::none());
    }
    if WIDE.load(std::sync::atomic::Ordering::Relaxed) {
        b = b.force_wide_buffers(true);
    }
    let mut img = b.read(&bytes[..])?;
    if LIN.load(std::sync::atomic::Ordering::Relaxed) {
        img.request_color_encoding(jxl_oxide::EnumColourEncoding::srgb_linear(jxl_oxide::RenderingIntent::Relative));
    }
    let render = img.render_frame(0)?;
    let fb = render.image_all_channels();
    let decode_s = t.elapsed().as_secs_f64();

    let mut notes = vec![];
    if describe_it {
        notes = describe(&img, &render);
    }
    let (dw, dh, ch) = (fb.width(), fb.height(), fb.channels());
    let buf = fb.buf();
    let mut stats: Vec<ChStats> = (0..ch).map(|_| ChStats::new()).collect();
    for px in buf.chunks_exact(ch) {
        for (c, v) in px.iter().enumerate() {
            stats[c].add(*v);
        }
    }
    // Cells for the 1/8 scale comparison with the preview, and the mean luma of the visible part.
    let vis_w = dw.min(geom.w.saturating_sub(x0));
    let vis_h = dh.min(geom.h.saturating_sub(y0));
    let (cx0, cy0) = (x0 / CELL, y0 / CELL);
    let cw = (x0 + vis_w).div_ceil(CELL) - cx0;
    let chh = (y0 + vis_h).div_ceil(CELL) - cy0;
    let mut sums = vec![[0f64; 3]; cw * chh];
    let mut counts = vec![0u32; cw * chh];
    let mut lum_sum = 0f64;
    for y in 0..vis_h {
        for x in 0..vis_w {
            let p = &buf[(y * dw + x) * ch..];
            let cell = ((y0 + y) / CELL - cy0) * cw + ((x0 + x) / CELL - cx0);
            for c in 0..3.min(ch) {
                sums[cell][c] += p[c] as f64;
            }
            counts[cell] += 1;
            lum_sum += luma(p[0], p[1], p[2]) as f64;
        }
    }
    let mean_lin_luma = lum_sum / (vis_w * vis_h).max(1) as f64;
    Ok(TileOut {
        idx,
        x0,
        y0,
        dw,
        dh,
        ch,
        bytes: bytes.len(),
        head: bytes[..bytes.len().min(16)].to_vec(),
        decode_s,
        stats,
        mean_lin_luma,
        cells: (cx0, cy0, cw, chh, sums, counts),
        pix: if keep_pix { Some(buf.to_vec()) } else { None },
        notes,
    })
}

fn save_rgb_png(path: &Path, w: usize, h: usize, rgb: &[f32], gain: f32) {
    let mut out = Vec::with_capacity(w * h * 3);
    for p in rgb.chunks_exact(3) {
        for c in p {
            out.push((lin_to_srgb(*c * gain) * 255.0 + 0.5) as u8);
        }
    }
    if let Some(img) = image::RgbImage::from_raw(w as u32, h as u32, out) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match img.save(path) {
            Ok(()) => println!("wrote {}", path.display()),
            Err(e) => println!("could not write {}: {e}", path.display()),
        }
    }
}

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut file: Option<PathBuf> = None;
    let mut all = false;
    let mut out_dir: Option<PathBuf> = None;
    let mut want: Vec<usize> = vec![];
    let mut ifd_sel: Option<usize> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--all" => all = true,
            "--wide" => WIDE.store(true, std::sync::atomic::Ordering::Relaxed),
            "--lin" => LIN.store(true, std::sync::atomic::Ordering::Relaxed),
            "--out" => out_dir = it.next().map(PathBuf::from),
            "--ifd" => ifd_sel = it.next().and_then(|v| v.parse().ok()),
            s => match s.parse::<usize>() {
                Ok(n) => want.push(n),
                Err(_) => file = Some(PathBuf::from(s)),
            },
        }
    }
    let path = file.ok_or("usage: jxl_probe <file.dng> [--all] [--out dir] [tile...]")?;

    println!("== file: {}  ({} bytes)", path.display(), std::fs::metadata(&path)?.len());

    // What rawler makes of it today.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rawler::decode_file(&path))) {
        Ok(Ok(raw)) => println!("rawler::decode_file: OK {}x{} cpp {}", raw.width, raw.height, raw.cpp),
        Ok(Err(e)) => println!("rawler::decode_file: {e:?}"),
        Err(_) => println!("rawler::decode_file: PANIC"),
    }

    let mut tiff = Tiff::open(&path)?;
    println!("TIFF byte order: {}", if tiff.le { "little-endian (II)" } else { "big-endian (MM)" });
    let mut ifds = vec![];
    let first = tiff.first_ifd;
    tiff.walk(first, "IFD0".into(), &mut ifds, &mut HashSet::new())?;

    println!("\n== IFD overview ==");
    for ifd in &ifds {
        let g = |t: u16, tiff: &mut Tiff| tiff.first(ifd, t).map(|v| v.to_string()).unwrap_or("-".into());
        println!(
            "{:<18} @{:<9} NewSubfileType={:<3} {}x{} bps={} compression={} photometric={} spp={} tile={}x{}",
            ifd.path,
            ifd.offset,
            g(254, &mut tiff),
            g(256, &mut tiff),
            g(257, &mut tiff),
            g(258, &mut tiff),
            g(259, &mut tiff),
            g(262, &mut tiff),
            g(277, &mut tiff),
            g(322, &mut tiff),
            g(323, &mut tiff)
        );
    }

    let mut main_idx = None;
    for (i, ifd) in ifds.iter().enumerate() {
        if tiff.first(ifd, 259) == Some(52546) {
            main_idx = Some(i);
            break;
        }
    }
    if let Some(i) = ifd_sel {
        main_idx = Some(i);
    }
    let Some(main_idx) = main_idx else {
        return Err("no IFD with Compression 52546".into());
    };
    let main = &ifds[main_idx];
    println!("\n== main (JPEG XL) IFD: {} ==", main.path);
    for e in main.entries.clone() {
        println!("  {}", tiff.show(&e));
        if matches!(e.tag, 51008 | 51009 | 51022) {
            for l in tiff.opcodes(&e) {
                println!("        {l}");
            }
        }
    }
    println!("\n== IFD0 tags ==");
    for e in ifds[0].entries.clone() {
        if e.tag == 700 || e.tag == 34675 {
            println!("  {:>6} {:<26} (skipped, {} bytes)", e.tag, tag_name(e.tag), e.count);
            continue;
        }
        println!("  {}", tiff.show(&e));
    }

    let get = |tiff: &mut Tiff, t: u16| tiff.first(main, t);
    let (w, h) = (get(&mut tiff, 256).unwrap() as usize, get(&mut tiff, 257).unwrap() as usize);
    let (tw, tl) = (get(&mut tiff, 322).ok_or("no TileWidth")? as usize, get(&mut tiff, 323).ok_or("no TileLength")? as usize);
    let offs = tiff.uints(&main.get(324).ok_or("no TileOffsets")?)?;
    let cnts = tiff.uints(&main.get(325).ok_or("no TileByteCounts")?)?;
    let (across, down) = (w.div_ceil(tw), h.div_ceil(tl));
    let geom = Geom { w, h, tw, tl, across, down };
    let n = across * down;
    println!("\n== tiles ==");
    println!(
        "image {w}x{h}, tile {tw}x{tl}, {across} across x {down} down = {n} tiles; TileOffsets has {}, TileByteCounts has {}",
        offs.len(),
        cnts.len()
    );
    println!(
        "tile bytes: min {} max {} mean {:.0} total {}; edge tile nominal visible size: right {}x{}, bottom {}x{}",
        cnts.iter().min().unwrap(),
        cnts.iter().max().unwrap(),
        cnts.iter().sum::<u64>() as f64 / cnts.len() as f64,
        cnts.iter().sum::<u64>(),
        w - (across - 1) * tw,
        tl,
        tw,
        h - (down - 1) * tl
    );
    if offs.len() != n || cnts.len() != n {
        return Err("tile table size mismatch".into());
    }

    if want.is_empty() {
        want = vec![0, (down / 2) * across + across / 2, across - 1, (down - 1) * across, n - 1];
        want.dedup();
    }

    // The preview, for the sanity check.
    let params = rawler::decoders::RawDecodeParams::default();
    let preview = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rawler::analyze::extract_preview_pixels(&path, &params))).ok().and_then(|r| r.ok()).map(|d| d.to_rgb8());
    let thumb = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rawler::analyze::extract_thumbnail_pixels(&path, &params))).ok().and_then(|r| r.ok()).map(|d| d.to_rgb8());
    println!("preview: {:?}   thumbnail: {:?}", preview.as_ref().map(|p| (p.width(), p.height())), thumb.as_ref().map(|p| (p.width(), p.height())));
    // Preview region mean (sRGB decoded to linear) for a rect in full-image coordinates.
    let prev_region = |x0: usize, y0: usize, rw: usize, rh: usize| -> Option<(f64, f64)> {
        let p = preview.as_ref()?;
        let (sx, sy) = (p.width() as f64 / w as f64, p.height() as f64 / h as f64);
        let (px0, py0) = ((x0 as f64 * sx).round() as u32, (y0 as f64 * sy).round() as u32);
        let (px1, py1) = ((((x0 + rw) as f64 * sx).round() as u32).min(p.width()), (((y0 + rh) as f64 * sy).round() as u32).min(p.height()));
        let (mut coded, mut lin, mut cnt) = (0f64, 0f64, 0f64);
        for y in py0..py1 {
            for x in px0..px1 {
                let q = p.get_pixel(x, y).0;
                let (r, g, b) = (q[0] as f32 / 255.0, q[1] as f32 / 255.0, q[2] as f32 / 255.0);
                coded += luma(r, g, b) as f64;
                lin += luma(srgb_to_lin(r), srgb_to_lin(g), srgb_to_lin(b)) as f64;
                cnt += 1.0;
            }
        }
        if cnt == 0.0 { None } else { Some((coded / cnt, lin / cnt)) }
    };

    println!("\n== single tiles (each decoded alone, single-threaded jxl-oxide) ==");
    let mut first_done = false;
    for &idx in &want {
        if idx >= n {
            println!("tile {idx}: out of range");
            continue;
        }
        let describe_it = !first_done;
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| analyze_tile(&path, &offs, &cnts, &geom, idx, true, describe_it, true)));
        let t = match res {
            Ok(Ok(t)) => t,
            Ok(Err(e)) => {
                println!("tile {idx}: DECODE ERROR: {e}");
                continue;
            }
            Err(_) => {
                println!("tile {idx}: PANIC in jxl-oxide");
                continue;
            }
        };
        first_done = true;
        let (col, row) = geom.rc(idx);
        println!(
            "\ntile {idx} (col {col}, row {row}) at ({}, {}): {} bytes, starts {:02x?}",
            t.x0, t.y0, t.bytes, t.head
        );
        for l in &t.notes {
            println!("   header: {l}");
        }
        println!(
            "   decoded {}x{} with {} channels (nominal tile {}x{}) in {:.1} ms{}",
            t.dw,
            t.dh,
            t.ch,
            tw,
            tl,
            t.decode_s * 1000.0,
            if (t.dw, t.dh) != (tw, tl) { "   <-- NOT the nominal size" } else { "" }
        );
        let mut st = t.stats.clone();
        for (c, s) in st.iter_mut().enumerate() {
            println!("   ch{c}: {}", s.line(["R", "G", "B", "extra3", "extra4"].get(c).copied().unwrap_or("x")));
        }
        let (vis_w, vis_h) = (t.dw.min(w.saturating_sub(t.x0)), t.dh.min(h.saturating_sub(t.y0)));
        if let Some((coded, lin)) = prev_region(t.x0, t.y0, vis_w, vis_h) {
            println!(
                "   mean linear luma: decoded tile {:.5} (sRGB-coded {:.4}) | preview region: linear {:.5}, coded {:.4} | ratio decoded/preview(linear) = {:.3}",
                t.mean_lin_luma,
                lin_to_srgb(t.mean_lin_luma as f32),
                lin,
                coded,
                t.mean_lin_luma / lin
            );
        }
        if let (Some(dir), Some(pix)) = (&out_dir, &t.pix) {
            if t.ch >= 3 {
                let mut rgb = Vec::with_capacity(t.dw * t.dh * 3);
                for p in pix.chunks_exact(t.ch) {
                    rgb.extend_from_slice(&p[..3]);
                }
                {
                    let bytes: Vec<u8> = rgb.iter().flat_map(|v| v.to_le_bytes()).collect();
                    let _ = std::fs::write(dir.join(format!("tile{idx}.f32")), bytes);
                }
                save_rgb_png(&dir.join(format!("tile{idx}_raw.png")), t.dw, t.dh, &rgb, 1.0);
                let gain = 0.18 / t.mean_lin_luma.max(1e-6) as f32;
                save_rgb_png(&dir.join(format!("tile{idx}_gain.png")), t.dw, t.dh, &rgb, gain);
            }
        }
    }

    if !all {
        return Ok(());
    }

    // --------------------------------------------------------------- every tile, in parallel
    println!("\n== all {n} tiles, parallel (rayon, one thread per tile) ==");
    let t0 = Instant::now();
    let results: Vec<Result<TileOut, String>> = (0..n)
        .into_par_iter()
        .map(|i| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| analyze_tile(&path, &offs, &cnts, &geom, i, false, false, true)))
                .map_err(|_| format!("tile {i}: panic"))
                .and_then(|r| r.map_err(|e| format!("tile {i}: {e}")))
        })
        .collect();
    let wall = t0.elapsed().as_secs_f64();
    let failures: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    println!("wall time {wall:.2} s for {} tiles, {} failures {:?}", n, failures.len(), failures.iter().take(5).collect::<Vec<_>>());
    if !failures.is_empty() {
        let failed_idx: Vec<usize> = results.iter().enumerate().filter(|(_, r)| r.is_err()).map(|(i, _)| i).collect();
        for &i in &failed_idx {
            let was = WIDE.swap(true, std::sync::atomic::Ordering::Relaxed);
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| analyze_tile(&path, &offs, &cnts, &geom, i, false, false, true)));
            WIDE.store(was, std::sync::atomic::Ordering::Relaxed);
            match r {
                Ok(Ok(t)) => println!("  retry tile {i} with force_wide_buffers(true): OK, {}x{}x{}", t.dw, t.dh, t.ch),
                Ok(Err(e)) => println!("  retry tile {i} with force_wide_buffers(true): still fails: {e}"),
                Err(_) => println!("  retry tile {i} with force_wide_buffers(true): panic"),
            }
            println!("  tile {i}: {} bytes at offset {}", cnts[i], offs[i]);
        }
    }
    let tiles: Vec<&TileOut> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    if tiles.is_empty() {
        return Err("no tile decoded".into());
    }
    let cpu: f64 = tiles.iter().map(|t| t.decode_s).sum();
    println!(
        "sum of per-tile decode time {:.2} s  (mean {:.1} ms per tile, max {:.1} ms); logical CPUs {}",
        cpu,
        1000.0 * cpu / tiles.len() as f64,
        1000.0 * tiles.iter().map(|t| t.decode_s).fold(0.0, f64::max),
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0)
    );
    let mut sizes: std::collections::BTreeMap<(usize, usize, usize), usize> = Default::default();
    for t in &tiles {
        *sizes.entry((t.dw, t.dh, t.ch)).or_default() += 1;
    }
    println!("decoded tile sizes (w, h, channels) -> count: {sizes:?}");

    let ch = tiles[0].ch;
    let mut global: Vec<ChStats> = (0..ch).map(|_| ChStats::new()).collect();
    for t in &tiles {
        for c in 0..ch {
            global[c].merge(&t.stats[c]);
        }
    }
    for (c, s) in global.iter_mut().enumerate() {
        println!("whole image ch{c}: {}", s.line(["R", "G", "B", "extra3", "extra4"].get(c).copied().unwrap_or("x")));
    }

    // Assemble the 1/8 scale image.
    let (gw, gh) = (w.div_ceil(CELL), h.div_ceil(CELL));
    let mut gsum = vec![[0f64; 3]; gw * gh];
    let mut gcnt = vec![0u32; gw * gh];
    for t in &tiles {
        let (cx0, cy0, cw, chh, ref sums, ref counts) = t.cells;
        for cy in 0..chh {
            for cx in 0..cw {
                let gi = (cy0 + cy) * gw + cx0 + cx;
                for c in 0..3 {
                    gsum[gi][c] += sums[cy * cw + cx][c];
                }
                gcnt[gi] += counts[cy * cw + cx];
            }
        }
    }
    let small: Vec<f32> = gsum
        .iter()
        .zip(&gcnt)
        .flat_map(|(s, &c)| {
            let c = c.max(1) as f64;
            [(s[0] / c) as f32, (s[1] / c) as f32, (s[2] / c) as f32]
        })
        .collect();
    let lum_small: Vec<f64> = small.chunks_exact(3).map(|p| luma(p[0], p[1], p[2]) as f64).collect();
    let mut sorted = lum_small.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted[sorted.len() / 2];
    println!("1/{CELL} scale image {gw}x{gh}: luma median {median:.5}, mean {:.5}, max {:.4}", lum_small.iter().sum::<f64>() / lum_small.len() as f64, sorted.last().unwrap());
    if let Some(dir) = &out_dir {
        let bytes: Vec<u8> = small.iter().flat_map(|v| v.to_le_bytes()).collect();
        let _ = std::fs::write(dir.join("full8.f32"), bytes);
        if let Some(p) = &preview {
            let _ = p.save(dir.join("preview.png"));
        }
        let mut csv = String::from("idx,x0,y0,mean_lin_luma
");
        for t in &tiles {
            csv.push_str(&format!("{},{},{},{}
", t.idx, t.x0, t.y0, t.mean_lin_luma));
        }
        let _ = std::fs::write(dir.join("tiles.csv"), csv);
        save_rgb_png(&dir.join("full8_raw.png"), gw, gh, &small, 1.0);
        save_rgb_png(&dir.join("full8_gain.png"), gw, gh, &small, 0.18 / median.max(1e-6) as f32);
    }

    // Compare with the preview.
    if let Some(p) = &preview {
        let p = if (p.width() as usize, p.height() as usize) == (gw, gh) {
            p.clone()
        } else {
            println!("(resizing the preview {}x{} to {gw}x{gh})", p.width(), p.height());
            image::imageops::resize(p, gw as u32, gh as u32, image::imageops::FilterType::Triangle)
        };
        let prev_coded: Vec<f64> = p.pixels().map(|q| luma(q[0] as f32 / 255.0, q[1] as f32 / 255.0, q[2] as f32 / 255.0) as f64).collect();
        let prev_lin: Vec<f64> = p.pixels().map(|q| luma(srgb_to_lin(q[0] as f32 / 255.0), srgb_to_lin(q[1] as f32 / 255.0), srgb_to_lin(q[2] as f32 / 255.0)) as f64).collect();
        let dec_coded: Vec<f64> = lum_small.iter().map(|&l| lin_to_srgb(l as f32) as f64).collect();
        let dec_gain: Vec<f64> = lum_small.iter().map(|&l| lin_to_srgb((l / median * 0.18) as f32) as f64).collect();
        println!("pixel-level comparison over {} cells (1/{CELL} scale):", gw * gh);
        println!("   Pearson r  (decoded sRGB-coded luma  vs preview coded luma)  = {:.4}", pearson(&dec_coded, &prev_coded));
        println!("   Pearson r  (decoded linear luma      vs preview linear luma) = {:.4}", pearson(&lum_small, &prev_lin));
        println!("   Pearson r  (decoded auto-gain coded  vs preview coded luma)  = {:.4}", pearson(&dec_gain, &prev_coded));
        println!("   Spearman   (decoded luma             vs preview luma)        = {:.4}", spearman(&lum_small, &prev_coded));
        // Control: the same comparison with the preview shifted a long way (should be much lower).
        let (sx, sy) = (gw / 3, gh / 3);
        let shifted: Vec<f64> = (0..gw * gh).map(|i| prev_coded[((i / gw + sy) % gh) * gw + (i % gw + sx) % gw]).collect();
        println!("   control: Pearson r vs the preview shifted by ({sx},{sy}) cells = {:.4}", pearson(&dec_coded, &shifted));
        let flipped: Vec<f64> = (0..gw * gh).map(|i| prev_coded[(gh - 1 - i / gw) * gw + i % gw]).collect();
        println!("   control: Pearson r vs the preview flipped vertically        = {:.4}", pearson(&dec_coded, &flipped));
        // Tile level.
        let mut td = vec![];
        let mut tp = vec![];
        for t in &tiles {
            let (vw, vh) = (t.dw.min(w.saturating_sub(t.x0)), t.dh.min(h.saturating_sub(t.y0)));
            if let Some((_, lin)) = prev_region(t.x0, t.y0, vw, vh) {
                td.push(t.mean_lin_luma);
                tp.push(lin);
            }
        }
        let ratios: Vec<f64> = td.iter().zip(&tp).filter(|(_, p)| **p > 1e-4).map(|(d, p)| d / p).collect();
        let mut rs = ratios.clone();
        rs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "tile level ({} tiles): Pearson r of mean linear luma = {:.4}, Spearman = {:.4}; decoded/preview(linear) ratio p10 {:.3} median {:.3} p90 {:.3}",
            td.len(),
            pearson(&td, &tp),
            spearman(&td, &tp),
            rs[rs.len() / 10],
            rs[rs.len() / 2],
            rs[rs.len() * 9 / 10]
        );
    }
    if let Some(t) = &thumb {
        // Thumbnail comparison: resize the decoded 1/8 image down to the thumbnail and compare.
        let rgb8: Vec<u8> = small.iter().map(|&v| (lin_to_srgb(v) * 255.0 + 0.5) as u8).collect();
        if let Some(im) = image::RgbImage::from_raw(gw as u32, gh as u32, rgb8) {
            let r = image::imageops::resize(&im, t.width(), t.height(), image::imageops::FilterType::Triangle);
            let a: Vec<f64> = r.pixels().map(|q| luma(q[0] as f32, q[1] as f32, q[2] as f32) as f64).collect();
            let b: Vec<f64> = t.pixels().map(|q| luma(q[0] as f32, q[1] as f32, q[2] as f32) as f64).collect();
            println!("thumbnail {}x{}: Pearson r (decoded sRGB-coded luma vs thumbnail luma) = {:.4}", t.width(), t.height(), pearson(&a, &b));
        }
    }
    Ok(())
}

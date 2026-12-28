//! Capture time — when the shutter fired, as distinct from when the file
//! landed on this disk.
//!
//! Storylight has always used the filesystem mtime as a stand-in for capture
//! time (`scan` in this crate builds `Shot::captured` from it, and
//! `describe_collection` builds a collection's whole date range from it).
//! On a camera card that is exactly right: the camera stamps mtime at the
//! moment of exposure, and verified import copies it across, so an imported
//! collection reads back with correct times and nothing here is needed.
//!
//! It is wrong for every folder that arrived any other way. A plain file
//! copy, a Lightroom export, or a restore from backup stamps mtime with the
//! *copy* time, and the shoot silently redates itself. Observed 2026-08-09:
//! "Sunset April 24, 2026" (shot 19:07–19:09 on the 24th, per its own EXIF)
//! displayed as "April 27, 4:49pm – 4:52pm", which is when it was written to
//! E: — and the neighbouring Courthouse Falls collection displayed the same
//! range, because it was copied in the same three minutes.
//!
//! There is no way to tell the two cases apart from the outside, so mtime
//! cannot be trusted even as a heuristic. This module reads the authority
//! instead.

use std::fs;
use std::path::Path;

use chrono::{Local, NaiveDateTime, TimeZone};

use crate::{ext_of, is_raw_path, PanicQuiet};

/// What the two clocks say about one file.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FileTimes {
    pub path: String,
    /// EXIF `DateTimeOriginal` as unix seconds, or `None` if the file has no
    /// readable capture time (no EXIF, an unsupported raw, a truncated file).
    pub captured: Option<i64>,
    /// Filesystem mtime as unix seconds.
    pub mtime: Option<i64>,
}

impl FileTimes {
    /// Whether mtime disagrees with capture time by more than `tolerance`
    /// seconds. `false` when there is no capture time to compare against —
    /// an unreadable file is not evidence of a wrong mtime.
    pub fn drifted(&self, tolerance: i64) -> bool {
        match (self.captured, self.mtime) {
            (Some(c), Some(m)) => (c - m).abs() > tolerance,
            _ => false,
        }
    }
}

/// Read both clocks for one file.
pub fn times_of(p: &Path) -> FileTimes {
    FileTimes {
        path: crate::pathkey::from_path(p),
        captured: capture_time(p),
        mtime: mtime_of(p),
    }
}

/// The filesystem mtime, in unix seconds.
pub fn mtime_of(p: &Path) -> Option<i64> {
    let md = fs::metadata(p).ok()?;
    let t: chrono::DateTime<Local> = md.modified().ok()?.into();
    Some(t.timestamp())
}

/// EXIF `DateTimeOriginal`, in unix seconds.
///
/// Two readers, because neither covers the library on its own:
/// `kamadak-exif` handles JPEG/TIFF/HEIF but not Canon's CR3 container, and
/// `rawler` handles raw files but nothing else. Raw extensions go to rawler
/// first and fall back, everything else the other way around.
///
/// EXIF timestamps carry no zone, so the string is read as **local time** —
/// the same assumption the rest of the app makes about mtime, which keeps
/// the two comparable. A photo imported across a timezone change will be off
/// by the offset; that is a known limit of the format, not of this code.
///
/// `OffsetTimeOriginal` is deliberately NOT applied (#891, measured on JW's 13,656 photos): his R5 writes a fixed -05:00 all year, ignoring daylight saving
/// (6,097 summer photos say -05:00 while the machine and his phone are at -04:00), so obeying it would split a shoot shared with the phone by an hour.
pub fn capture_time(p: &Path) -> Option<i64> {
    if is_raw_path(p) {
        capture_time_rawler(p).or_else(|| capture_time_exif(p))
    } else {
        capture_time_exif(p).or_else(|| capture_time_rawler(p))
    }
}

/// `kamadak-exif`: JPEG, TIFF, HEIF, PNG, WebP.
fn capture_time_exif(p: &Path) -> Option<i64> {
    let file = fs::File::open(p).ok()?;
    let mut r = std::io::BufReader::new(file);
    let ex = exif::Reader::new().read_from_container(&mut r).ok()?;
    // DateTimeOriginal is the shutter; DateTime is "file changed" and is the
    // fallback only because some converters drop the former.
    for tag in [exif::Tag::DateTimeOriginal, exif::Tag::DateTimeDigitized, exif::Tag::DateTime] {
        if let Some(f) = ex.get_field(tag, exif::In::PRIMARY) {
            let s = f.display_value().to_string();
            if let Some(t) = parse_exif_datetime(&s) {
                return Some(t);
            }
        }
    }
    None
}

/// Whether rawler may be handed this file at all: it must carry a TIFF or ISO-BMFF
/// header. rawler reads bogus sizes out of a zeroed or truncated header and tries a
/// multi-GB allocation, which aborts the process and which `catch_unwind` cannot
/// stop (#127), so every rawler call in this module asks first (#391).
fn rawler_may_read(p: &Path) -> bool {
    crate::looks_like_raw(p)
}

/// The EXIF `OffsetTimeOriginal` a file carries, if any (`"-05:00"`).
///
/// Diagnostic: it is what tells a timezone difference apart from a genuinely
/// wrong mtime, and the two need very different treatment.
pub fn capture_offset(p: &Path) -> Option<String> {
    if !rawler_may_read(p) {
        return None;
    }
    let _quiet = PanicQuiet::new();
    let owned = p.to_path_buf();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let rawfile = rawler::rawsource::RawSource::new(&owned).ok()?;
        let decoder = rawler::get_decoder(&rawfile).ok()?;
        let meta = decoder.raw_metadata(&rawfile, &Default::default()).ok()?;
        meta.exif
            .offset_time_original
            .clone()
            .or_else(|| meta.exif.offset_time.clone())
            .map(|s| s.trim().trim_matches('"').to_string())
    }))
    .ok()
    .flatten()
}

/// `rawler`: CR3 and the other raw containers.
///
/// Wrapped in `catch_unwind` for the reason documented on `thumbnail_jpeg` —
/// rawler can *panic* rather than return `Err` on an unusual real file, and a
/// panic here would take down whatever background pass is walking the library.
fn capture_time_rawler(p: &Path) -> Option<i64> {
    if !rawler_may_read(p) {
        return None;
    }
    let _quiet = PanicQuiet::new();
    let owned = p.to_path_buf();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let rawfile = rawler::rawsource::RawSource::new(&owned).ok()?;
        let decoder = rawler::get_decoder(&rawfile).ok()?;
        let meta = decoder.raw_metadata(&rawfile, &Default::default()).ok()?;
        meta.exif.date_time_original.as_deref().and_then(parse_exif_datetime)
    }))
    .ok()
    .flatten()
}

/// The camera facts we lift out of a file's metadata once, during indexing, and
/// store in the catalog so nothing downstream has to re-decode to know them
/// (the DCP model, #60 capture time, #120 camera-fact tags, the info readout).
/// All optional — a file may carry any subset. Serialized to the `photos.exif`
/// JSON blob; `model` and `captured_at` are also promoted to columns.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ExifFacts {
    pub make: Option<String>,
    /// Camera body, e.g. "Canon EOS R5". Promoted to the `camera_model` column.
    pub model: Option<String>,
    pub serial: Option<String>,
    pub lens: Option<String>,
    pub iso: Option<u32>,
    /// Shutter as it's spoken: "1/200", "0.5s".
    pub shutter: Option<String>,
    /// F-number, e.g. 2.8.
    pub aperture: Option<f32>,
    /// Focal length in mm.
    pub focal_mm: Option<f32>,
    pub orientation: Option<u16>,
    /// EXIF DateTimeOriginal as unix seconds — the real capture time (#60).
    pub captured_at: Option<i64>,
    /// Display-oriented pixel dimensions: the EXIF orientation is already applied
    /// (a quarter-turn portrait reports height > width), so `height > width`
    /// means portrait and the aspect is ready to use without re-consulting
    /// `orientation`. rawler's EXIF struct doesn't carry dimensions, so these come
    /// from the header (a DNG's raw IFD, any other format's `dummy` decode), never
    /// a pixel decode. Promoted to the `photos.width`/`height` columns (v12).
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// The camera blended several exposures into this frame (a Canon CR3 whose maker note's MultiExp, 0x4021, says on).
    /// Its data carries the white balance already (#712), so the decode takes it out again and a cached picture made
    /// before that is stale: the thumbnail and rendered-picture keys of such a photo carry a marker (#716). Always
    /// written by an EXIF read, so a photo without the key has not been read since the fact existed.
    #[serde(default)]
    pub multi_exposure: bool,
    /// The stored size is the picture's ([`picture_rect`]), not the sensor plane's (#1190). Always written true by an EXIF read, so
    /// a photo without the key has a size from before and is read once more.
    #[serde(default)]
    pub picture_size: bool,
}

/// Whether a CR3's maker note says a multiple exposure is on: MultiExp (0x4021) reads `[size, on, control, shots, shot]`,
/// `[20, 0, 0, 0, 1]` for a normal frame. Header only. Any other format is no.
fn multi_exposure_on(decoder: &dyn rawler::decoders::Decoder) -> bool {
    use rawler::analyze::FormatDump;
    use rawler::formats::tiff::reader::TiffReader;
    if decoder.format_hint() != rawler::decoders::FormatHint::CR3 {
        return false;
    }
    let FormatDump::Cr3(dump) = decoder.format_dump() else { return false };
    dump.filebox
        .moov
        .cr3desc
        .as_ref()
        .and_then(|d| d.cmt3.tiff.root_ifd().get_entry(0x4021u16))
        .is_some_and(|e| e.value.count() > 1 && e.value.force_u16(1) != 0)
}

/// The rectangle `[x, y, w, h]` of a sensor plane that is the picture: the
/// camera's default crop (`crop`), else the active area (the sensor without
/// its masked optical-black border), else the whole plane. That is the frame
/// Lightroom shows (8192x5464 on an R5, not the 8352x5586 plane). Clamped into the
/// plane and made an even SIZE (the half-size demosaic works on 2x2 quads); an odd
/// ORIGIN is kept. A degenerate rectangle is the whole plane. The one rule for the
/// stored size (#1190) and the pipeline's working image (#219).
pub fn picture_rect(crop: Option<rawler::imgop::Rect>, active: Option<rawler::imgop::Rect>, fw: usize, fh: usize) -> [usize; 4] {
    let whole = [0, 0, fw & !1, fh & !1];
    let Some(r) = crop.or(active) else { return whole };
    let x = r.p.x.min(fw.saturating_sub(2));
    let y = r.p.y.min(fh.saturating_sub(2));
    let w = r.d.w.min(fw - x) & !1;
    let h = r.d.h.min(fh - y) & !1;
    if w < 2 || h < 2 {
        whole
    } else {
        [x, y, w, h]
    }
}

/// The width and height of a raw's picture ([`picture_rect`]) without decoding its
/// pixels. A DNG's areas come from its raw IFD, read as rawler's DNG decoder reads
/// them, because its `raw_image` decodes every pixel whatever `dummy` says (about
/// 268 MB of samples for an Enhanced-NR file). Every other decoder honours `dummy`
/// and builds the geometry, areas included, from the header.
fn picture_dims(decoder: &dyn rawler::decoders::Decoder, rawfile: &rawler::rawsource::RawSource) -> Option<(u32, u32)> {
    use rawler::decoders::{FormatHint, WellKnownIFD};
    use rawler::imgop::{Dim2, Point, Rect};
    use rawler::tags::{DngTag, TiffCommonTag};
    let (crop, active, w, h) = if decoder.format_hint() == FormatHint::DNG {
        let ifd = decoder.ifd(WellKnownIFD::Raw).ok()??;
        let edge = |tag: TiffCommonTag| ifd.get_entry(tag)?.get_u32(0).ok().flatten();
        let four = |tag: DngTag, n: usize| ifd.get_entry(tag).filter(|e| e.value.count() as usize >= n).map(|e| (0..n).map(|i| e.force_usize(i)).collect::<Vec<_>>());
        let active = four(DngTag::ActiveArea, 4).map(|a| Rect::new_with_dng(&[a[0], a[1], a[2], a[3]]));
        // the default crop is counted from the active area's corner
        let origin = active.map_or((0, 0), |a| (a.p.x, a.p.y));
        let crop = four(DngTag::DefaultCropOrigin, 2)
            .zip(four(DngTag::DefaultCropSize, 2))
            .map(|(p, d)| Rect::new(Point::new(p[0] + origin.0, p[1] + origin.1), Dim2::new(d[0], d[1])));
        (crop, active, edge(TiffCommonTag::ImageWidth)? as usize, edge(TiffCommonTag::ImageLength)? as usize)
    } else {
        let r = decoder.raw_image(rawfile, &Default::default(), true).ok()?;
        (r.crop_area, r.active_area, r.width, r.height)
    };
    let [_, _, w, h] = picture_rect(crop, active, w, h);
    Some((w as u32, h as u32))
}

/// Whether rawler 0.8 can decode a DNG's pixels, from the `Compression` and
/// `SampleFormat` codes in its raw IFD: uncompressed (1), lossless JPEG (7),
/// deflate (8), lossy JPEG (34892) and JPEG XL (52546, integer or float).
/// Lightroom 14 and later write a merged -HDR.dng as half-float JPEG XL, which
/// stock rawler 0.8 fails on (HDR WP1, 2026-09-05) and the pinned fork decodes
/// (#545), as it does a Lightroom 12.5 merge (Deflate float). Anything else is
/// not a compression rawler lists.
pub fn pixels_readable(compression: u32, _sample_format: u32) -> bool {
    matches!(compression, 1 | 7 | 8 | 34892 | 52546)
}

/// Whether Storylight can read a DNG's pixels, judged from its raw IFD alone: no
/// pixel decode, a few bytes of header, so it is cheap enough to ask for every
/// derived DNG in a collection. Why not the catalog's decode error: the analysis
/// pass decodes the embedded preview, which Lightroom's unreadable merges have, so
/// a pixel failure never reaches the catalog. `None` when the file is not a DNG
/// rawler can open at all (the caller treats that as unreadable).
pub fn dng_pixels_readable(p: &Path) -> Option<bool> {
    use rawler::decoders::{FormatHint, WellKnownIFD};
    use rawler::tags::TiffCommonTag;
    if !is_raw_path(p) || !crate::looks_like_raw(p) {
        return None; // the same refusal as raw_metadata (#127): a zeroed header can abort rawler
    }
    let _quiet = PanicQuiet::new();
    let owned = p.to_path_buf();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let rawfile = rawler::rawsource::RawSource::new(&owned).ok()?;
        let decoder = rawler::get_decoder(&rawfile).ok()?;
        if decoder.format_hint() != FormatHint::DNG {
            return None;
        }
        let ifd = decoder.ifd(WellKnownIFD::Raw).ok()??;
        let code = |tag: TiffCommonTag| ifd.get_entry(tag)?.get_u32(0).ok().flatten();
        let compression = code(TiffCommonTag::Compression)?;
        let sample_format = code(TiffCommonTag::SampleFormat).unwrap_or(1);
        Some(pixels_readable(compression, sample_format))
    }))
    .ok()
    .flatten()
}

/// A raw's metadata plus its display-oriented pixel dimensions, read from the
/// header alone — the shared front half of [`read_exif`] and [`read_shot_info`].
/// Raws only; `catch_unwind`-guarded because rawler can *panic* on an unusual
/// file.
fn raw_metadata(p: &Path) -> Option<(rawler::decoders::RawMetadata, Option<(u32, u32)>, bool)> {
    if !is_raw_path(p) {
        return None;
    }
    // A zeroed or truncated header can make rawler attempt a multi-GB
    // allocation, which ABORTS the process — catch_unwind cannot stop that
    // (#127). This runs on every Develop open now (the Technical card), so
    // refuse such a file before rawler sees it; the 16-byte check is free.
    if !crate::looks_like_raw(p) {
        return None;
    }
    let _quiet = PanicQuiet::new();
    let owned = p.to_path_buf();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let rawfile = rawler::rawsource::RawSource::new(&owned).ok()?;
        let decoder = rawler::get_decoder(&rawfile).ok()?;
        let meta = decoder.raw_metadata(&rawfile, &Default::default()).ok()?;
        // rawler's EXIF struct carries no dimensions, so read them from the
        // header (see `picture_dims`). These are as the sensor lies; apply the EXIF
        // orientation so a portrait frame reports height > width.
        let dims = picture_dims(decoder.as_ref(), &rawfile)
            .filter(|&(w, h)| w > 0 && h > 0)
            .map(|(w, h)| if matches!(meta.exif.orientation, Some(5 | 6 | 7 | 8)) { (h, w) } else { (w, h) });
        Some((meta, dims, multi_exposure_on(decoder.as_ref())))
    }))
    .ok()
    .flatten()
}

/// Read a raw's camera facts from its metadata alone — no pixel decode, so it's
/// cheap enough for a background index pass. Raws only for now (the library is
/// raws); a still picture that is not a raw gets its size and EXIF basics from its header ([`read_image_facts`], #244), any other
/// file returns `None`. `catch_unwind`-guarded for the same reason
/// as the other rawler calls here: rawler can *panic* on an unusual file.
pub fn read_exif(p: &Path) -> Option<ExifFacts> {
    let Some((meta, dims, multi_exposure)) = raw_metadata(p) else {
        // Not a raw (or not one rawler can read): a still picture still gets the facts its header holds (#244).
        return read_image_facts(p);
    };
    let ex = &meta.exif;
    Some(ExifFacts {
        make: clean_str(&meta.make),
        model: clean_str(&meta.model),
        serial: ex.serial_number.as_deref().and_then(clean_str),
        lens: ex.lens_model.as_deref().and_then(clean_str),
        iso: ex.iso_speed_ratings.map(|v| v as u32).or(ex.iso_speed),
        shutter: ex.exposure_time.as_ref().map(rational_shutter),
        aperture: ex.fnumber.as_ref().and_then(rational_f32),
        focal_mm: ex.focal_length.as_ref().and_then(rational_f32),
        orientation: ex.orientation,
        captured_at: ex.date_time_original.as_deref().and_then(parse_exif_datetime),
        width: dims.map(|d| d.0),
        height: dims.map(|d| d.1),
        multi_exposure,
        picture_size: true,
    })
}

/// The camera facts of a still picture that is not a raw (a JPEG, PNG or TIFF), from its header alone (#244): its display-oriented
/// size (the EXIF orientation applied, as for a raw), and what `kamadak-exif` finds: make, model, ISO, orientation and capture time.
/// `None` for anything else (a movie, a damaged file, a file no reader opens), so such a file is tried again by the next pass, not
/// given made-up facts. Guarded against a decoder panic like the raw readers.
fn read_image_facts(p: &Path) -> Option<ExifFacts> {
    let ext = crate::ext_of(p)?;
    if !crate::IMG_EXTS.contains(&ext.as_str()) {
        return None;
    }
    let owned = p.to_path_buf();
    let _quiet = PanicQuiet::new();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let (w, h) = image::ImageReader::open(&owned).ok()?.with_guessed_format().ok()?.into_dimensions().ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let mut facts = ExifFacts::default();
        if let Ok(file) = fs::File::open(&owned) {
            if let Ok(ex) = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(file)) {
                let text = |tag: exif::Tag| {
                    ex.get_field(tag, exif::In::PRIMARY).and_then(|f| clean_str(f.display_value().to_string().trim_matches('"')))
                };
                facts.make = text(exif::Tag::Make);
                facts.model = text(exif::Tag::Model);
                facts.lens = text(exif::Tag::LensModel);
                facts.iso = ex.get_field(exif::Tag::PhotographicSensitivity, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0));
                facts.orientation = ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0)).map(|v| v as u16);
            }
        }
        facts.captured_at = capture_time_exif(&owned);
        let turned = matches!(facts.orientation, Some(5 | 6 | 7 | 8));
        let (w, h) = if turned { (h, w) } else { (w, h) };
        facts.width = Some(w);
        facts.height = Some(h);
        facts.picture_size = true; // a still's header size is its picture's: read once, not asked again (#1190)
        Some(facts)
    }))
    .ok()
    .flatten()
}

/// Every label [`read_shot_info`] can emit. The UI orders the Technical card by
/// these exact strings (`TECH_FIELDS_DEFAULT` in `ui/develop.js`), so renaming
/// one here without there would silently drop that row to the bottom and lose
/// it from a saved order. `tech_card_order_lists_every_label` pins the two.
pub const SHOT_INFO_LABELS: [&str; 18] = [
    "Camera", "Lens", "Focal length", "Aperture", "Shutter", "ISO", "Exp. comp.", "Mode", "Metering",
    "Flash", "White bal.", "Distance", "Size", "File", "Serial", "Location", "Artist", "Copyright",
];

/// The Develop Info tab's "Technical" card: everything the camera recorded about
/// how the shot was taken, as ready-to-show (label, value) rows in a
/// photographer's reading order. Only rows the file actually carries are
/// returned — no "—" padding. Read live from the file's header (milliseconds;
/// no pixel decode, a DNG's size comes from its IFD) rather than from the
/// catalog's stored `ExifFacts`, because it shows more than the index needs to
/// store. Raws only, like [`read_exif`].
pub fn read_shot_info(p: &Path) -> Option<Vec<(String, String)>> {
    let (meta, dims, _) = raw_metadata(p)?;
    let ex = &meta.exif;
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, v: Option<String>| {
        debug_assert!(SHOT_INFO_LABELS.contains(&k), "{k} is not in SHOT_INFO_LABELS");
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            rows.push((k.to_string(), v));
        }
    };

    // The body. Canon's model already starts with the make ("Canon EOS R5");
    // others don't ("ILCE-7M4"), so the make is added only when missing.
    let make = clean_str(&meta.make);
    let model = clean_str(&meta.model);
    add("Camera", camera_text(make, model));
    add("Lens", ex.lens_model.as_deref().and_then(clean_str));
    add("Focal length", ex.focal_length.as_ref().and_then(rational_f32).map(|mm| format!("{} mm", trim_num(mm, 1))));

    // The exposure triangle, then what shaped it.
    add("Aperture", ex.fnumber.as_ref().and_then(rational_f32).map(|f| format!("f/{}", trim_num(f, 1))));
    add("Shutter", ex.exposure_time.as_ref().map(rational_shutter).map(|s| shutter_text(&s)));
    add("ISO", ex.iso_speed_ratings.map(|v| v as u32).or(ex.iso_speed).map(|v| v.to_string()));
    add("Exp. comp.", ex.exposure_bias.as_ref().and_then(|b| {
        (b.d != 0).then(|| ev_text(b.n as f32 / b.d as f32))
    }));
    add("Mode", ex.exposure_program.and_then(exposure_program_name).map(str::to_string));
    add("Metering", ex.metering_mode.and_then(metering_name).map(str::to_string));
    add("Flash", ex.flash.map(flash_text));
    add("White bal.", ex.white_balance.map(|w| if w == 1 { "Manual" } else { "Auto" }.to_string()));
    add("Distance", ex.subject_distance.as_ref().and_then(rational_f32).filter(|m| *m > 0.0 && m.is_finite() && *m < 1e6)
        .map(|m| format!("{} m", trim_num(m, 2))));

    // The file itself.
    add("Size", dims.map(|(w, h)| format!("{w} × {h} · {} MP", trim_num(w as f32 * h as f32 / 1e6, 1))));
    add("File", {
        let ext = ext_of(p).map(|e| e.to_uppercase());
        let bytes = fs::metadata(p).ok().map(|m| m.len());
        match (ext, bytes) {
            (Some(e), Some(b)) => Some(format!("{e} · {} MB", trim_num(b as f32 / 1_048_576.0, 1))),
            (e, _) => e,
        }
    });
    add("Serial", ex.serial_number.as_deref().and_then(clean_str));
    add("Location", gps_text(ex));
    add("Artist", ex.artist.as_deref().and_then(clean_str));
    add("Copyright", ex.copyright.as_deref().and_then(clean_str));
    Some(rows)
}

/// The body's name. Most makers repeat the make in the model ("Canon" +
/// "Canon EOS R5"); Nikon's make is the company ("NIKON CORPORATION" +
/// "NIKON Z 6"), so compare on the make's first word, not the whole string.
fn camera_text(make: Option<String>, model: Option<String>) -> Option<String> {
    match (make, model) {
        (Some(mk), Some(md)) => {
            let brand = mk.split_whitespace().next().unwrap_or(&mk).to_lowercase();
            if md.to_lowercase().starts_with(&brand) { Some(md) } else { Some(format!("{mk} {md}")) }
        }
        (None, md) => md,
        (mk, None) => mk,
    }
}

/// One spelling for every shutter speed: "1/200 s", "0.5 s", "30 s".
/// `rational_shutter` (shared with the stored EXIF facts) says "1/200" / "0.5s".
fn shutter_text(s: &str) -> String {
    format!("{} s", s.trim_end_matches('s').trim())
}

/// A number without trailing zeros: 2.8 → "2.8", 35.0 → "35".
fn trim_num(v: f32, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// Exposure compensation the way a camera shows it: "0 EV", "+⅓ EV" is
/// usually stored as 0.33, so one decimal ("+0.3 EV").
fn ev_text(ev: f32) -> String {
    if ev.abs() < 0.05 {
        return "0 EV".into();
    }
    format!("{}{} EV", if ev > 0.0 { "+" } else { "−" }, trim_num(ev.abs(), 1))
}

/// EXIF ExposureProgram (0x8822).
fn exposure_program_name(v: u16) -> Option<&'static str> {
    Some(match v {
        1 => "Manual",
        2 => "Program",
        3 => "Aperture priority",
        4 => "Shutter priority",
        5 => "Creative",
        6 => "Action",
        7 => "Portrait",
        8 => "Landscape",
        _ => return None,
    })
}

/// EXIF MeteringMode (0x9207). 5 is "multi-segment"; Canon calls it
/// Evaluative, Nikon Matrix — "Evaluative" for this Canon shooter's library.
fn metering_name(v: u16) -> Option<&'static str> {
    Some(match v {
        1 => "Average",
        2 => "Center-weighted",
        3 => "Spot",
        4 => "Multi-spot",
        5 => "Evaluative",
        6 => "Partial",
        _ => return None,
    })
}

/// EXIF Flash (0x9209) is a bit field: bit 0 fired, bits 3–4 the mode, bit 5
/// "no flash function".
fn flash_text(v: u16) -> String {
    if v & 0x20 != 0 {
        return "None".into();
    }
    let fired = v & 1 != 0;
    let mode = (v >> 3) & 3;
    match (fired, mode) {
        (true, 3) => "Fired (auto)".into(),
        (true, _) => "Fired".into(),
        (false, 2) => "Off".into(),
        (false, _) => "Did not fire".into(),
    }
}

#[cfg(test)]
mod rawler_guard_tests {
    use super::*;

    /// #391: the capture-time readers handed every file to rawler with no header
    /// check. A zeroed header (a failed card copy) gets no rawler call at all.
    #[test]
    fn rawler_is_only_asked_about_files_with_a_raw_header() {
        let dir = std::env::temp_dir().join(format!("sl-rawler-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let zeroed = dir.join("zeroed.CR2");
        std::fs::write(&zeroed, vec![0u8; 4096]).unwrap();
        let tiff = dir.join("ok.CR2");
        let mut bytes = b"II* ".to_vec();
        bytes.extend(vec![0u8; 64]);
        std::fs::write(&tiff, bytes).unwrap();
        let short = dir.join("short.CR2");
        std::fs::write(&short, b"II").unwrap();

        assert!(!rawler_may_read(&zeroed), "a zeroed header is refused");
        assert!(!rawler_may_read(&short), "a file too short to have a header is refused");
        assert!(rawler_may_read(&tiff), "a TIFF header passes");
        assert_eq!(capture_time(&zeroed), None);
        assert_eq!(capture_offset(&zeroed), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod shot_info_tests {
    use super::*;

    #[test]
    fn numbers_read_the_way_a_photographer_writes_them() {
        assert_eq!(trim_num(2.8, 1), "2.8");
        assert_eq!(trim_num(35.0, 1), "35");
        assert_eq!(trim_num(1.25, 2), "1.25");
        assert_eq!(ev_text(0.0), "0 EV");
        assert_eq!(ev_text(1.0 / 3.0), "+0.3 EV");
        assert_eq!(ev_text(-2.0 / 3.0), "−0.7 EV");
    }

    #[test]
    fn camera_and_shutter_read_once_and_consistently() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(camera_text(s("Canon"), s("Canon EOS R5")).as_deref(), Some("Canon EOS R5"));
        assert_eq!(camera_text(s("NIKON CORPORATION"), s("NIKON Z 6")).as_deref(), Some("NIKON Z 6"));
        assert_eq!(camera_text(s("SONY"), s("ILCE-7M4")).as_deref(), Some("SONY ILCE-7M4"));
        assert_eq!(shutter_text("1/200"), "1/200 s");
        assert_eq!(shutter_text("0.5s"), "0.5 s");
        assert_eq!(shutter_text("30s"), "30 s");
    }

    /// The UI's Technical-card order (`TECH_FIELDS_DEFAULT`, ui/develop.js) must
    /// name exactly the labels Rust emits. A label renamed on one side only
    /// would fall to "other" and vanish from a saved order without any error.
    /// (A source scan, like the app's `develop_js_sends_only_fields_that_exist`:
    /// the JS list is data, and there is no JS runtime in `cargo test`.)
    #[test]
    fn tech_card_order_lists_every_label() {
        let js = include_str!("../../../ui/develop.js");
        let start = js.find("const TECH_FIELDS_DEFAULT = [").expect("TECH_FIELDS_DEFAULT in develop.js");
        let body = &js[start..];
        let body = &body[body.find('[').unwrap() + 1..body.find("];").unwrap()];
        let mut js_labels: Vec<&str> = body.split('"').skip(1).step_by(2).collect();
        let mut rust_labels = SHOT_INFO_LABELS.to_vec();
        js_labels.sort();
        rust_labels.sort();
        assert_eq!(js_labels, rust_labels, "ui/develop.js TECH_FIELDS_DEFAULT vs SHOT_INFO_LABELS");
    }

    #[test]
    fn a_zeroed_header_is_refused_before_rawler_sees_it() {
        let p = std::env::temp_dir().join(format!("sl-zeroed-{}.CR2", std::process::id()));
        std::fs::write(&p, [0u8; 4096]).unwrap();
        assert!(read_shot_info(&p).is_none());
        assert!(read_exif(&p).is_none());
        let _ = std::fs::remove_file(&p);
    }

    /// A DNG with one uncompressed 16-bit RGB image in its root IFD (the layout
    /// of Lightroom's Enhanced-NR files), written with rawler's own writer.
    /// `pixels_past_eof` points the pixel strip beyond the end of the file, so
    /// decoding the pixels fails while the header stays readable.
    fn write_tiny_dng(p: &Path, w: usize, h: usize, orientation: Option<u16>, pixels_past_eof: bool) {
        use rawler::dng::{writer::DngWriter, DngCompression, DNG_VERSION_V1_4};
        use rawler::tags::TiffCommonTag;
        let file = std::io::BufWriter::new(std::fs::File::create(p).unwrap());
        let mut dng = DngWriter::new(file, DNG_VERSION_V1_4).unwrap();
        if let Some(o) = orientation {
            dng.root_ifd_mut().add_tag(TiffCommonTag::Orientation, o);
        }
        let mut raw = dng.subframe_on_root(0);
        raw.rgb_image_u16(&vec![1000u16; w * h * 3], w, h, DngCompression::Uncompressed, 1).unwrap();
        if pixels_past_eof {
            raw.ifd_mut().add_tag(TiffCommonTag::StripOffsets, &vec![0x4000_0000u32]);
        }
        raw.finalize().unwrap();
        dng.close().unwrap();
    }

    /// [`write_tiny_dng`] for a sensor with a border: `active` is DNG's ActiveArea [top, left, bottom, right], `crop` its default
    /// crop [x, y, w, h] inside the active area.
    fn write_bordered_dng(p: &Path, w: usize, h: usize, orientation: Option<u16>, active: Option<[u32; 4]>, crop: Option<[u32; 4]>) {
        use rawler::dng::{writer::DngWriter, DngCompression, DNG_VERSION_V1_4};
        use rawler::tags::{DngTag, TiffCommonTag};
        let file = std::io::BufWriter::new(std::fs::File::create(p).unwrap());
        let mut dng = DngWriter::new(file, DNG_VERSION_V1_4).unwrap();
        if let Some(o) = orientation {
            dng.root_ifd_mut().add_tag(TiffCommonTag::Orientation, o);
        }
        let mut raw = dng.subframe_on_root(0);
        raw.rgb_image_u16(&vec![1000u16; w * h * 3], w, h, DngCompression::Uncompressed, 1).unwrap();
        if let Some(a) = active {
            raw.ifd_mut().add_tag(DngTag::ActiveArea, &a.to_vec());
        }
        if let Some([x, y, cw, ch]) = crop {
            raw.ifd_mut().add_tag(DngTag::DefaultCropOrigin, &vec![x, y]);
            raw.ifd_mut().add_tag(DngTag::DefaultCropSize, &vec![cw, ch]);
        }
        raw.finalize().unwrap();
        dng.close().unwrap();
    }

    /// The picture rectangle of the file as the pipeline decodes it: the same rule over the decoder's own crop and active areas,
    /// turned by the orientation.
    fn decoded_picture_size(p: &Path) -> (u32, u32) {
        let rawfile = rawler::rawsource::RawSource::new(p).unwrap();
        let decoder = rawler::get_decoder(&rawfile).unwrap();
        let raw = decoder.raw_image(&rawfile, &Default::default(), false).unwrap();
        let [_, _, w, h] = picture_rect(raw.crop_area, raw.active_area, raw.width, raw.height);
        let meta = decoder.raw_metadata(&rawfile, &Default::default()).unwrap();
        if matches!(meta.exif.orientation, Some(5..=8)) { (h as u32, w as u32) } else { (w as u32, h as u32) }
    }

    /// #1190: a raw's stored size is the picture's (its default crop, else its active area), not the sensor plane's with its border.
    #[test]
    fn a_bordered_dng_reports_the_pictures_size_as_it_is_decoded() {
        let dir = std::env::temp_dir().join(format!("sl-a_bordered_dng-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let border = Some([2, 4, 42, 64]); // a 60 x 40 active area in a 68 x 44 plane
        for (name, orientation, active, crop, want) in [
            ("crop.dng", None, border, Some([2, 2, 56, 36]), (56, 36)),
            ("crop-portrait.dng", Some(6), border, Some([2, 2, 56, 36]), (36, 56)),
            ("active-only.dng", None, border, None, (60, 40)),
            ("crop-only.dng", Some(8), None, Some([1, 1, 63, 41]), (40, 62)),
            ("plain.dng", None, None, None, (68, 44)),
        ] {
            let p = dir.join(name);
            write_bordered_dng(&p, 68, 44, orientation, active, crop);
            let f = read_exif(&p).expect("facts");
            assert_eq!((f.width, f.height), (Some(want.0), Some(want.1)), "{name}");
            assert_eq!(decoded_picture_size(&p), want, "{name}: what the decode shows");
            assert!(f.picture_size, "{name}: marked as the picture's size");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// CR3 and CR2, by hand (no photo goes in git): every raw under STORYLIGHT_TEST_RAWS (one folder) reports the size its full
    /// decode shows. `cargo test -p storylight-ingest real_raws_report -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs STORYLIGHT_TEST_RAWS: a folder of raws"]
    fn real_raws_report_the_size_their_decode_shows() {
        let dir = std::env::var("STORYLIGHT_TEST_RAWS").expect("set STORYLIGHT_TEST_RAWS");
        let mut seen = std::collections::BTreeMap::new();
        let mut unread = Vec::new();
        for p in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| is_raw_path(p)) {
            let Some(f) = read_exif(&p) else {
                unread.push(format!("{} {} bytes, {}", crate::ext_of(&p).unwrap(), std::fs::metadata(&p).unwrap().len(), p.file_name().unwrap().to_string_lossy().split('_').next().unwrap_or("")));
                continue;
            };
            let kind = format!("{} {:?} {:?}", crate::ext_of(&p).unwrap(), f.model, f.orientation);
            if seen.contains_key(&kind) {
                continue;
            }
            assert_eq!((f.width.unwrap(), f.height.unwrap()), decoded_picture_size(&p), "{kind}");
            seen.insert(kind, (f.width, f.height));
        }
        println!("{seen:#?}\nunreadable: {unread:#?}");
        assert!(!seen.is_empty());
    }

    /// A DNG's size comes from its raw IFD, not from decoding its pixels (rawler
    /// 0.8 decodes them whatever `dummy` says: 268 MB for an Enhanced-NR file),
    /// and the EXIF orientation still turns a portrait frame upright.
    #[test]
    fn a_dng_reports_its_size_without_decoding_its_pixels() {
        let dir = std::env::temp_dir().join(format!("sl-a_dng_reports_its_size-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let landscape = dir.join("landscape.dng");
        write_tiny_dng(&landscape, 6, 4, None, false);
        let f = read_exif(&landscape).expect("a DNG has camera facts");
        assert_eq!((f.width, f.height), (Some(6), Some(4)));

        let portrait = dir.join("portrait.dng");
        write_tiny_dng(&portrait, 6, 4, Some(6), true);
        let f = read_exif(&portrait).expect("a DNG with an unreadable pixel strip still has camera facts");
        assert_eq!((f.width, f.height), (Some(4), Some(6)), "sensor 6x4 turned by orientation 6");
        let rows = read_shot_info(&portrait).expect("shot info");
        assert!(rows.iter().any(|(k, v)| k == "Size" && v.starts_with("4 × 6")), "{rows:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Which DNG compressions the pinned rawler can decode, by the codes in its raw IFD:
    /// uncompressed (1), lossless JPEG (7), deflate (8), lossy JPEG (34892), and
    /// JPEG XL (52546), integer or float: Lightroom 14 and later write the merged
    /// -HDR.dng as half-float JPEG XL, which stock rawler 0.8 fails on (HDR WP1,
    /// 2026-09-05) and the fork reads (#545).
    #[test]
    fn the_pixel_readability_table() {
        const FLOAT: u32 = 3;
        const INT: u32 = 1;
        for (c, f, readable, what) in [
            (1, INT, true, "uncompressed"),
            (7, INT, true, "lossless JPEG"),
            (8, INT, true, "deflate integer"),
            (8, FLOAT, true, "deflate float (Lightroom 12.5's merged DNG)"),
            (34892, INT, true, "lossy JPEG"),
            (52546, INT, true, "JPEG XL integer"),
            (52546, FLOAT, true, "JPEG XL float (Lightroom 14+'s merged DNG, #545)"),
            (9, INT, false, "an unknown compression"),
            (0, INT, false, "no compression code"),
        ] {
            assert_eq!(pixels_readable(c, f), readable, "{what}");
        }
    }

    /// The wrapper reads the raw IFD of a real DNG file: a DNG that rawler's writer
    /// made uncompressed is readable; a file that is not a DNG, or whose header is
    /// not one, has no answer (the caller treats that as unreadable).
    #[test]
    fn a_dng_file_is_judged_from_its_header_and_a_non_dng_has_no_answer() {
        let dir = std::env::temp_dir().join(format!("sl-dng_pixels_readable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ok = dir.join("ok.dng");
        write_tiny_dng(&ok, 6, 4, None, false);
        assert_eq!(dng_pixels_readable(&ok), Some(true));
        // The pixel strip pointing past the end of the file does not matter: only the header is read.
        let past = dir.join("past.dng");
        write_tiny_dng(&past, 6, 4, None, true);
        assert_eq!(dng_pixels_readable(&past), Some(true), "the pixels are never touched");
        let text = dir.join("notes.dng");
        std::fs::write(&text, b"not a tiff at all").unwrap();
        assert_eq!(dng_pixels_readable(&text), None);
        let zeroed = dir.join("zeroed.dng");
        std::fs::write(&zeroed, [0u8; 4096]).unwrap();
        assert_eq!(dng_pixels_readable(&zeroed), None, "refused before rawler sees a zeroed header (#127)");
        assert_eq!(dng_pixels_readable(&dir.join("missing.dng")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real files, by hand (they live on JW's drive): `cargo test -p
    /// storylight-ingest real_lightroom -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_lightroom_merged_dngs() {
        let readable = Path::new("E:/Photography/2025/_GP_8866-HDR.dng"); // Lightroom 12.5: DNG 1.4, Deflate float
        let unreadable = Path::new("E:/Photography/2025/Beach/_GP_0793-HDR.dng"); // Lightroom 14+: JPEG XL float
        assert_eq!(dng_pixels_readable(readable), Some(true), "{}", readable.display());
        assert_eq!(dng_pixels_readable(unreadable), Some(true), "{}", unreadable.display());
    }

    /// What asking costs: every `-HDR.dng` under JW's Photography folder, one header
    /// read each (library_brackets asks once per derived DNG when a collection opens).
    #[test]
    #[ignore]
    fn real_header_checks_are_cheap() {
        let mut files = Vec::new();
        let mut stack = vec![std::path::PathBuf::from("E:/Photography")];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().ends_with("-hdr.dng")) {
                    files.push(p);
                }
            }
        }
        assert!(!files.is_empty(), "no -HDR.dng files under E:/Photography");
        let t = std::time::Instant::now();
        let answers: Vec<Option<bool>> = files.iter().map(|p| dng_pixels_readable(p)).collect();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let n = |a: Option<bool>| answers.iter().filter(|x| **x == a).count();
        println!(
            "{} derived DNGs: {} readable, {} unreadable, {} no answer; {:.0} ms in all, {:.1} ms each",
            files.len(), n(Some(true)), n(Some(false)), n(None), ms, ms / files.len() as f64
        );
    }

    #[test]
    fn flash_bits_decode() {
        assert_eq!(flash_text(0x0000), "Did not fire");
        assert_eq!(flash_text(0x0010), "Off"); // compulsory off
        assert_eq!(flash_text(0x0001), "Fired");
        assert_eq!(flash_text(0x0019), "Fired (auto)");
        assert_eq!(flash_text(0x0020), "None"); // no flash function
    }

    #[test]
    fn codes_name_what_the_camera_did() {
        assert_eq!(exposure_program_name(3), Some("Aperture priority"));
        assert_eq!(exposure_program_name(0), None);
        assert_eq!(metering_name(5), Some("Evaluative"));
        assert_eq!(metering_name(255), None);
    }

    #[test]
    fn a_non_raw_has_no_shot_info() {
        assert!(read_shot_info(Path::new("photo.jpg")).is_none());
    }

    /// Against a real raw: `SL_TEST_RAW=<path> cargo test -p storylight-ingest
    /// shot_info_from_a_real_raw -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn shot_info_from_a_real_raw() {
        let p = std::env::var("SL_TEST_RAW").expect("set SL_TEST_RAW to a raw file");
        let rows = read_shot_info(Path::new(&p)).expect("a raw has shot info");
        for (k, v) in &rows {
            eprintln!("{k:>12}  {v}");
        }
        let keys: Vec<&str> = rows.iter().map(|(k, _)| k.as_str()).collect();
        for want in ["Camera", "Aperture", "Shutter", "ISO", "Size", "File"] {
            assert!(keys.contains(&want), "missing {want}: {keys:?}");
        }
    }
}

/// Decimal degrees from EXIF's degrees/minutes/seconds, signed by the ref.
fn gps_text(ex: &rawler::exif::Exif) -> Option<String> {
    let dms = |v: &[rawler::formats::tiff::Rational; 3]| -> Option<f64> {
        let p = |r: &rawler::formats::tiff::Rational| (r.d != 0).then(|| r.n as f64 / r.d as f64);
        Some(p(&v[0])? + p(&v[1])? / 60.0 + p(&v[2])? / 3600.0)
    };
    let ex = ex.gps.as_ref()?;
    let lat = dms(ex.gps_latitude.as_ref()?)?;
    let lon = dms(ex.gps_longitude.as_ref()?)?;
    let lat = if ex.gps_latitude_ref.as_deref().is_some_and(|r| r.trim().starts_with('S')) { -lat } else { lat };
    let lon = if ex.gps_longitude_ref.as_deref().is_some_and(|r| r.trim().starts_with('W')) { -lon } else { lon };
    (lat != 0.0 || lon != 0.0).then(|| format!("{lat:.5}, {lon:.5}"))
}

/// The camera-fact tags derivable from EXIF alone — no model, no pixels (#120).
/// All from fields already in the stored blob, so adding one here re-tags every
/// already-indexed photo on the next read (no re-index). The scene tags (face,
/// landscape, silhouette, …) need the model (#81) and are not here.
///
/// - `wide`/`tall`     — orientation (aspect).
/// - `wide-angle`/`telephoto` — focal length (≤24 mm / ≥135 mm).
/// - `low-light`       — ISO ≥ 3200.
/// - `long-exposure`/`action` — shutter (≥1 s / ≤1/1000 s).
/// - `daylight`/`night` — local capture hour (06–18 / 21–05).
///
/// Lowercase, stable order.
pub fn tags_from_exif(f: &ExifFacts) -> Vec<String> {
    let mut tags: Vec<&'static str> = Vec::new();

    // Shape from the stored, display-oriented dimensions when we have them
    // (schema v12): they already have the EXIF rotation applied, and they are
    // the truth for a file whose orientation tag is missing or lying — which
    // includes every non-raw, and CR3, whose `RawImage.orientation` reads
    // Normal (see `exif_orientation` in the pipeline crate).
    //
    // Orientation is only the fallback now, for rows indexed before v12
    // backfilled dimensions. A square frame counts as "wide": it is not tall,
    // and something has to break the tie.
    match (f.width, f.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => tags.push(if h > w { "tall" } else { "wide" }),
        _ => match f.orientation {
            Some(5) | Some(6) | Some(7) | Some(8) => tags.push("tall"),
            _ => tags.push("wide"),
        },
    }

    // Angle of view from focal length (full-frame). Normal-ish lengths get no tag.
    if let Some(mm) = f.focal_mm {
        if mm <= 24.0 {
            tags.push("wide-angle");
        } else if mm >= 135.0 {
            tags.push("telephoto");
        }
    }

    if f.iso.is_some_and(|iso| iso >= 3200) {
        tags.push("low-light");
    }

    // Motion from shutter. `shutter` is formatted "1/N" under a second and "Ns"
    // at or over one second, so its shape is the test.
    if let Some(s) = f.shutter.as_deref() {
        if is_long_exposure(s) {
            tags.push("long-exposure");
        } else if is_fast_shutter(s) {
            tags.push("action");
        }
    }

    // The EXIF capture time is parsed as local (see parse_exif_datetime), so its
    // hour is the wall-clock hour the shutter fired. Dawn/dusk (05–06, 18–21)
    // are deliberately left untagged — neither daylight nor night.
    if let Some(ts) = f.captured_at {
        use chrono::Timelike;
        if let chrono::LocalResult::Single(dt) = Local.timestamp_opt(ts, 0) {
            let h = dt.hour();
            if h >= 21 || h < 5 {
                tags.push("night");
            } else if (6..=18).contains(&h) {
                tags.push("daylight");
            }
        }
    }

    tags.into_iter().map(str::to_string).collect()
}

/// A shutter at or over a second — waterfalls, light trails, night. The `>=1 s`
/// branch of `rational_shutter` formats as "Ns" (no slash); the sub-second one
/// as "1/N", so the absence of a slash is the test.
fn is_long_exposure(shutter: &str) -> bool {
    shutter.ends_with('s') && !shutter.contains('/')
}

/// A shutter at or under 1/1000 s — frozen motion (derby, wildlife, a band).
fn is_fast_shutter(shutter: &str) -> bool {
    shutter
        .strip_prefix("1/")
        .and_then(|d| d.parse::<u32>().ok())
        .is_some_and(|d| d >= 1000)
}

fn clean_str(s: &str) -> Option<String> {
    let t = s.trim().trim_matches('"').trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn rational_f32(r: &rawler::formats::tiff::Rational) -> Option<f32> {
    (r.d != 0).then(|| r.n as f32 / r.d as f32)
}

/// A shutter speed the way a photographer reads it: "1/200" when under a second,
/// otherwise "0.5s".
fn rational_shutter(r: &rawler::formats::tiff::Rational) -> String {
    fraction_shutter(r.n as u64, r.d as u64)
}

/// [`rational_shutter`] for a fraction `n / d` of a second. A zero denominator or numerator is unknown. Under a second it is "1/N"
/// only when 1/N is the speed (within 2%): 0.4 s is "0.4s", not "1/3", and 0.8 s is "0.8s", not "1/1" (QLT-20).
fn fraction_shutter(n: u64, d: u64) -> String {
    if d == 0 || n == 0 {
        return "—".into();
    }
    let secs = n as f64 / d as f64;
    if secs < 1.0 {
        let denom = d as f64 / n as f64;
        let whole = denom.round();
        if whole >= 2.0 && (denom - whole).abs() / whole <= 0.02 {
            return format!("1/{}", whole as u64);
        }
    }
    format!("{}s", (secs * 10.0).round() / 10.0)
}

#[cfg(test)]
mod shutter_tests {
    use super::fraction_shutter;

    #[test]
    fn a_shutter_speed_reads_as_a_fraction_only_when_it_is_one() {
        assert_eq!(fraction_shutter(1, 200), "1/200");
        assert_eq!(fraction_shutter(10, 3000), "1/300", "a camera's own denominator");
        assert_eq!(fraction_shutter(1, 8000), "1/8000");
        assert_eq!(fraction_shutter(1, 2), "1/2");
        assert_eq!(fraction_shutter(4, 10), "0.4s", "not 1/3");
        assert_eq!(fraction_shutter(8, 10), "0.8s", "not 1/1");
        assert_eq!(fraction_shutter(3, 10), "0.3s");
        assert_eq!(fraction_shutter(1, 1), "1s");
        assert_eq!(fraction_shutter(5, 1), "5s");
        assert_eq!(fraction_shutter(25, 10), "2.5s");
        assert_eq!(fraction_shutter(0, 1), "—", "a zero numerator is unknown");
        assert_eq!(fraction_shutter(1, 0), "—");
    }
}

/// EXIF's own format, `YYYY:MM:DD HH:MM:SS`, read as local time.
fn parse_exif_datetime(s: &str) -> Option<i64> {
    let s = s.trim().trim_matches('"');
    let naive = NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
        .ok()?;
    // A DST-ambiguous local time resolves to the earlier of the two; a
    // nonexistent one (spring-forward gap) has no answer and is dropped.
    Local.from_local_datetime(&naive).earliest().map(|t| t.timestamp())
}

/// Whether a drift between mtime and EXIF looks like a clock offset or like a
/// file that was copied.
///
/// Kept because it is what makes a drift *readable* — "this folder was
/// copied" and "this camera was on another clock" look identical until you
/// classify them. It was also the safety guard for the one-off repair pass on
/// 2026-08-09, which rewrote 7383 copy-shifted mtimes across the library; that
/// write path was deleted immediately afterwards rather than kept, since
/// nothing should be rewriting originals routinely and the real fix is to
/// date a collection from EXIF rather than mtime (TODO.md).
///
/// Observed 2026-08-09 across the real library:
///
/// - **Safari**: 1547 of 4097 frames "drifted" — by 3599–3601 seconds, every
///   one of them. That is one hour, and it is an artifact of how a naive
///   local timestamp on an exFAT card is read back across a DST boundary
///   (the camera's own `OffsetTimeOriginal` says `-08:00`, the machine reads
///   at `-04:00`). Those mtimes are *correct*; rewriting them from EXIF would
///   have silently shifted 1481 originals by an hour, and this classifier is
///   what stopped it.
/// - **Sunset April 24, 2026**: all 16 frames drifted by ~250,900 seconds —
///   2.9 days, not hour-aligned. That is a copy: the files were written to E:
///   on the 27th and mtime records the copy, not the shutter.
///
/// So a drift within a couple of seconds of a whole number of hours is
/// treated as a clock offset and left alone by default. Nothing else
/// distinguishes the two cases from the outside: `OffsetTimeOriginal` records
/// the zone the *camera* was set to, which is routinely stale on a trip, so
/// it cannot be trusted as the authority either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Drift {
    /// mtime and EXIF agree (within tolerance).
    None,
    /// Off by a whole number of hours — a zone or DST reading difference.
    ClockOffset,
    /// Off by something that is not a whole number of hours — a copy.
    Copied,
}

/// Drift smaller than this is agreement, not drift. A minute, because a
/// camera writes the file a few seconds after the shutter and an in-camera
/// HDR merge takes longer still (`BH1A2594-HDR.dng`, 3 s).
pub const AGREE_SECS: i64 = 60;

/// How far from an exact hour still reads as a clock offset. Two *minutes*,
/// not two seconds: Safari's hour-shifted frames land anywhere from 3599 to
/// 3674 seconds out, because the shift is an hour plus however long the
/// camera took to finish writing. A tight window classified 82 of them as
/// copies and would have rewritten them.
///
/// The bias is deliberate. Too wide and a real copy that happens to land near
/// an hour boundary is skipped — the file keeps a wrong date until someone
/// looks again. Too narrow and a correct file is silently rewritten. Only one
/// of those is recoverable.
pub const NEAR_HOUR_SECS: i64 = 120;

/// Classify a drift of `secs` (mtime − capture).
///
/// `hours_within` is how close to an exact hour boundary still counts as a
/// clock offset; see [`NEAR_HOUR_SECS`] for why it is minutes, not seconds.
pub fn classify_drift(secs: i64, tolerance: i64, hours_within: i64) -> Drift {
    if secs.abs() <= tolerance {
        return Drift::None;
    }
    // How far this drift sits from the nearest whole hour.
    let from_hour = (secs.abs() % 3600).min(3600 - (secs.abs() % 3600));
    // Beyond about a day, "a whole number of hours" stops being evidence of a
    // zone difference and starts being a coincidence.
    if from_hour <= hours_within && secs.abs() <= 26 * 3600 {
        return Drift::ClockOffset;
    }
    Drift::Copied
}

/// #244: a picture file that is not a raw (a JPEG, PNG or TIFF) gets its dimensions stored too, from its header alone.
#[cfg(test)]
mod image_facts_tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sl-imgfacts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn jpeg(path: &Path, w: u32, h: u32) {
        image::RgbImage::from_pixel(w, h, image::Rgb([120, 60, 30])).save(path).unwrap();
    }

    /// The same JPEG with an EXIF block (little-endian TIFF: Orientation, then DateTime) put in after its start marker.
    fn with_exif(path: &Path, orientation: u16, datetime: &str) {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        let mut tiff: Vec<u8> = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
        tiff.extend_from_slice(&2u16.to_le_bytes());
        // Orientation: tag 0x0112, SHORT, one value, held in the entry
        tiff.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0]);
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        // DateTime: tag 0x0132, ASCII, 20 bytes at offset 38 (8 header + 2 count + 24 entries + 4 next)
        tiff.extend_from_slice(&[0x32, 0x01, 2, 0, 20, 0, 0, 0, 38, 0, 0, 0]);
        tiff.extend_from_slice(&[0, 0, 0, 0]);
        let mut text = datetime.as_bytes().to_vec();
        text.push(0);
        assert_eq!(text.len(), 20, "EXIF dates are 19 characters and a NUL");
        tiff.extend_from_slice(&text);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(&app1);
        out.extend_from_slice(&bytes[2..]);
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn a_plain_jpeg_gets_its_dimensions_from_the_header() {
        let dir = scratch("plain");
        let f = dir.join("a.jpg");
        jpeg(&f, 40, 20);
        let facts = read_exif(&f).expect("a JPEG's size is a fact");
        assert_eq!((facts.width, facts.height), (Some(40), Some(20)));
        assert!(facts.picture_size, "marked done, so the pass does not ask again (#1190)");
        assert_eq!((facts.orientation, facts.captured_at), (None, None), "no EXIF, so nothing is invented");
        assert!(!facts.multi_exposure);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_dimensions_are_as_displayed_so_a_quarter_turn_swaps_them() {
        let dir = scratch("turned");
        let f = dir.join("p.jpg");
        jpeg(&f, 40, 20);
        with_exif(&f, 6, "2026:03:04 05:06:07");
        let facts = read_exif(&f).unwrap();
        assert_eq!(facts.orientation, Some(6));
        assert_eq!((facts.width, facts.height), (Some(20), Some(40)), "orientation 6 turns a 40x20 file into a 20x40 picture");
        let g = dir.join("q.jpg");
        jpeg(&g, 40, 20);
        with_exif(&g, 3, "2026:03:04 05:06:07");
        let upside_down = read_exif(&g).unwrap();
        assert_eq!((upside_down.width, upside_down.height), (Some(40), Some(20)), "a half turn keeps the shape");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_jpegs_capture_time_is_stored_with_it() {
        let dir = scratch("time");
        let f = dir.join("t.jpg");
        jpeg(&f, 8, 8);
        with_exif(&f, 1, "2026:03:04 05:06:07");
        let facts = read_exif(&f).unwrap();
        assert_eq!(facts.captured_at, capture_time(&f), "the same time capture_time reads");
        assert!(facts.captured_at.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_png_and_a_tiff_get_theirs_too() {
        let dir = scratch("others");
        let (png, tif) = (dir.join("a.png"), dir.join("b.tif"));
        image::RgbImage::from_pixel(7, 5, image::Rgb([1, 2, 3])).save(&png).unwrap();
        image::RgbImage::from_pixel(9, 4, image::Rgb([1, 2, 3])).save(&tif).unwrap();
        let (a, b) = (read_exif(&png).unwrap(), read_exif(&tif).unwrap());
        assert_eq!((a.width, a.height), (Some(7), Some(5)));
        assert_eq!((b.width, b.height), (Some(9), Some(4)));
        assert!(a.picture_size && b.picture_size, "marked done, so the pass does not ask again (#1190)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_a_picture_gets_no_dimensions_and_no_panic() {
        let dir = scratch("junk");
        let f = dir.join("x.jpg");
        std::fs::write(&f, b"this is not a jpeg").unwrap();
        assert!(read_exif(&f).is_none(), "a broken file is left to the pass that retries it, not given made-up facts");
        let empty = dir.join("e.png");
        std::fs::write(&empty, b"").unwrap();
        assert!(read_exif(&empty).is_none());
        let video = dir.join("v.mp4");
        std::fs::write(&video, b"not a movie").unwrap();
        assert!(read_exif(&video).is_none(), "only still pictures are read this way");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! The file an export writes (docs/design/export.md section 3.3): a JPEG of the developed
//! pixels, 8-bit sRGB, 4:4:4, quality 100, with an embedded sRGB profile, the
//! camera's EXIF facts (Orientation 1: the rotation is in the pixels), the pick flag as XMP,
//! and a name that never replaces another file.
//!
//! The profile is built here, in code, from the sRGB definition (IEC 61966-2-1 primaries
//! adapted to D50, the piecewise transfer curve), so there is no third-party file to
//! credit or licence.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use exif::experimental::Writer as ExifWriter;
use exif::{Field, In, Rational, Tag, Value};
use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageEncoder};

use crate::capture::ExifFacts;

/// What goes into the file besides the pixels.
#[derive(Clone, Debug, Default)]
pub struct ExportMeta {
    /// The raw's camera facts: make, model, lens, ISO, shutter, aperture, focal length, capture time.
    pub facts: ExifFacts,
    /// Storylight's flag on the photo: 1 pick, -1 reject, 0 none. Written as `xmpDM:pick`, the
    /// property the XMP sidecars use.
    pub flag: i8,
}

/// An 8-bit sRGB profile (ICC v2.1, display class), about 1.6 KB.
pub fn srgb_icc() -> Vec<u8> {
    fn fixed(v: f64) -> [u8; 4] {
        ((v * 65536.0).round() as i32).to_be_bytes()
    }
    fn xyz(x: f64, y: f64, z: f64) -> Vec<u8> {
        let mut d = b"XYZ \0\0\0\0".to_vec();
        for v in [x, y, z] {
            d.extend_from_slice(&fixed(v));
        }
        d
    }
    // The sRGB transfer function, sampled at 1024 points as 16-bit values.
    let curve = {
        let mut d = b"curv\0\0\0\0".to_vec();
        d.extend_from_slice(&1024u32.to_be_bytes());
        for i in 0..1024u32 {
            let c = i as f64 / 1023.0;
            let lin = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            d.extend_from_slice(&((lin * 65535.0).round() as u16).to_be_bytes());
        }
        d
    };
    let text = |s: &str| {
        let mut d = b"text\0\0\0\0".to_vec();
        d.extend_from_slice(s.as_bytes());
        d.push(0);
        d
    };
    let desc = {
        // textDescriptionType: ASCII count, the text, then empty Unicode and ScriptCode parts.
        let name = b"sRGB IEC61966-2.1\0";
        let mut d = b"desc\0\0\0\0".to_vec();
        d.extend_from_slice(&(name.len() as u32).to_be_bytes());
        d.extend_from_slice(name);
        d.extend_from_slice(&[0u8; 4 + 4 + 2 + 1 + 67]);
        d
    };
    // The primaries as seen from D50 (Bradford), as every sRGB profile carries them.
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", desc),
        (b"cprt", text("No copyright, use freely")),
        (b"wtpt", xyz(0.9642, 1.0, 0.8249)),
        (b"rXYZ", xyz(0.4360747, 0.2225045, 0.0139322)),
        (b"gXYZ", xyz(0.3850649, 0.7168786, 0.0971045)),
        (b"bXYZ", xyz(0.1430804, 0.0606169, 0.7141733)),
        (b"rTRC", curve.clone()),
        (b"gTRC", curve.clone()),
        (b"bTRC", curve),
    ];
    let table_len = 4 + tags.len() * 12;
    let mut offset = 128 + table_len;
    let mut table = (tags.len() as u32).to_be_bytes().to_vec();
    let mut body = Vec::new();
    let mut shared: Option<(usize, usize)> = None; // the curve is stored once, three tags point at it
    for (sig, data) in &tags {
        let (at, len) = if &sig[1..] == b"TRC" {
            match shared {
                Some(s) => s,
                None => {
                    let s = (offset + body.len(), data.len());
                    body.extend_from_slice(data);
                    while body.len() % 4 != 0 {
                        body.push(0);
                    }
                    shared = Some(s);
                    s
                }
            }
        } else {
            let s = (offset + body.len(), data.len());
            body.extend_from_slice(data);
            while body.len() % 4 != 0 {
                body.push(0);
            }
            s
        };
        table.extend_from_slice(*sig);
        table.extend_from_slice(&(at as u32).to_be_bytes());
        table.extend_from_slice(&(len as u32).to_be_bytes());
    }
    offset += body.len();
    let mut header = vec![0u8; 128];
    header[0..4].copy_from_slice(&(offset as u32).to_be_bytes());
    header[8..12].copy_from_slice(&0x0210_0000u32.to_be_bytes()); // version 2.1
    header[12..16].copy_from_slice(b"mntr");
    header[16..20].copy_from_slice(b"RGB ");
    header[20..24].copy_from_slice(b"XYZ ");
    header[24..36].copy_from_slice(&[0x07, 0xCF, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]); // 1999-01-01 00:00:00
    header[36..40].copy_from_slice(b"acsp");
    header[40..44].copy_from_slice(b"MSFT");
    for (i, v) in [0.9642, 1.0, 0.8249].iter().enumerate() {
        header[68 + i * 4..72 + i * 4].copy_from_slice(&fixed(*v)); // the PCS illuminant, D50
    }
    let mut out = header;
    out.extend_from_slice(&table);
    out.extend_from_slice(&body);
    out
}

fn ascii(s: &str) -> Value {
    Value::Ascii(vec![s.as_bytes().to_vec()])
}

/// A positive decimal as a rational with a denominator of 1000 (aperture, focal length).
fn rational(v: f32) -> Rational {
    Rational { num: (v.max(0.0) * 1000.0).round() as u32, denom: 1000 }
}

/// "1/200" or "0.5s" (the facts' spelling) as an exposure time.
fn shutter(s: &str) -> Option<Rational> {
    let s = s.trim().trim_end_matches('s').trim();
    if let Some((n, d)) = s.split_once('/') {
        let (n, d): (u32, u32) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
        return (d > 0).then_some(Rational { num: n, denom: d });
    }
    let secs: f64 = s.parse().ok()?;
    (secs > 0.0).then(|| Rational { num: (secs * 1000.0).round() as u32, denom: 1000 })
}

/// The EXIF APP1 segment: the camera's facts and Orientation 1.
fn exif_segment(facts: &ExifFacts) -> Result<Vec<u8>> {
    let mut fields: Vec<Field> = Vec::new();
    let mut push = |tag: Tag, value: Value| fields.push(Field { tag, ifd_num: In::PRIMARY, value });
    if let Some(v) = &facts.make {
        push(Tag::Make, ascii(v));
    }
    if let Some(v) = &facts.model {
        push(Tag::Model, ascii(v));
    }
    // Rotation is baked into the pixels.
    push(Tag::Orientation, Value::Short(vec![1]));
    if let Some(r) = facts.shutter.as_deref().and_then(shutter) {
        push(Tag::ExposureTime, Value::Rational(vec![r]));
    }
    if let Some(a) = facts.aperture {
        push(Tag::FNumber, Value::Rational(vec![rational(a)]));
    }
    if let Some(iso) = facts.iso {
        push(Tag::PhotographicSensitivity, Value::Short(vec![iso.min(u16::MAX as u32) as u16]));
    }
    if let Some(f) = facts.focal_mm {
        push(Tag::FocalLength, Value::Rational(vec![rational(f)]));
    }
    if let Some(l) = &facts.lens {
        push(Tag::LensModel, ascii(l));
    }
    if let Some(at) = facts.captured_at {
        // The capture time is kept as seconds read through the local zone (the scan's convention).
        if let Some(t) = chrono::DateTime::from_timestamp(at, 0) {
            let local = t.with_timezone(&chrono::Local).naive_local();
            push(Tag::DateTimeOriginal, ascii(&local.format("%Y:%m:%d %H:%M:%S").to_string()));
        }
    }
    let mut writer = ExifWriter::new();
    for f in &fields {
        writer.push_field(f);
    }
    let mut tiff = std::io::Cursor::new(Vec::new());
    writer.write(&mut tiff, false).context("write the EXIF block")?;
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend_from_slice(&tiff.into_inner());
    segment(0xE1, &payload)
}

/// The XMP APP1 segment: the pick flag, as `xmpDM:pick`.
fn xmp_segment(meta: &ExportMeta) -> Result<Vec<u8>> {
    let xml = format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:xmpDM=\"http://ns.adobe.com/xmp/1.0/DynamicMedia/\" xmpDM:pick=\"{}\"/>\
         </rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>",
        meta.flag
    );
    let mut payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    payload.extend_from_slice(xml.as_bytes());
    segment(0xE1, &payload)
}

/// A JPEG marker segment: `FF marker`, the length (counting its own two bytes), the payload.
fn segment(marker: u8, payload: &[u8]) -> Result<Vec<u8>> {
    let len = payload.len() + 2;
    anyhow::ensure!(len <= u16::MAX as usize, "a JPEG segment cannot hold {} bytes", payload.len());
    let mut out = vec![0xFF, marker];
    out.extend_from_slice(&(len as u16).to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Encode `rgb` (8-bit, `w` x `h`, rows top to bottom) as a JPEG at `quality`, 4:4:4, with
/// the sRGB profile, the EXIF facts and the XMP flag.
pub fn encode_jpeg(rgb: &[u8], w: u32, h: u32, quality: u8, meta: &ExportMeta) -> Result<Vec<u8>> {
    anyhow::ensure!(rgb.len() == w as usize * h as usize * 3, "{} bytes is not a {w}x{h} RGB image", rgb.len());
    let mut jpeg = Vec::with_capacity(rgb.len() / 6);
    {
        let mut enc = JpegEncoder::new_with_quality(&mut jpeg, quality.clamp(1, 100));
        enc.set_icc_profile(srgb_icc()).map_err(|e| anyhow::anyhow!("{e}"))?;
        enc.write_image(rgb, w, h, ExtendedColorType::Rgb8).context("JPEG encode")?;
    }
    anyhow::ensure!(jpeg.starts_with(&[0xFF, 0xD8]), "the encoder did not start a JPEG");
    // Right after SOI: the EXIF block, then the XMP packet.
    let mut out = Vec::with_capacity(jpeg.len() + 4096);
    out.extend_from_slice(&jpeg[..2]);
    out.extend_from_slice(&exif_segment(&meta.facts)?);
    out.extend_from_slice(&xmp_segment(meta)?);
    out.extend_from_slice(&jpeg[2..]);
    Ok(out)
}

/// Write `bytes` as `<stem>.<ext>` in `dir` without replacing anything: when the name is taken
/// (the filesystem decides, so IMG_1.JPG counts as IMG_1.jpg on NTFS) the next free
/// `<stem>-2.<ext>`, `-3`, ... is used. A write that fails leaves no half file behind.
pub fn write_new(dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    for n in 1u32.. {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem}-{n}.{ext}") };
        let dest = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&dest) {
            Ok(mut f) => {
                return match f.write_all(bytes).and_then(|_| f.flush()) {
                    Ok(()) => Ok(dest),
                    Err(e) => {
                        drop(f);
                        let _ = std::fs::remove_file(&dest);
                        Err(e)
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("the loop only ends by returning")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> ExifFacts {
        ExifFacts {
            make: Some("Canon".into()),
            model: Some("Canon EOS R5".into()),
            lens: Some("RF85mm F1.2 L USM".into()),
            iso: Some(400),
            shutter: Some("1/200".into()),
            aperture: Some(2.8),
            focal_mm: Some(85.0),
            captured_at: Some(1_700_000_000),
            ..Default::default()
        }
    }

    fn picture(w: u32, h: u32) -> Vec<u8> {
        (0..w * h * 3).map(|i| ((i * 7) % 251) as u8).collect()
    }

    #[test]
    fn the_srgb_profile_is_well_formed() {
        let icc = srgb_icc();
        assert_eq!(u32::from_be_bytes(icc[0..4].try_into().unwrap()) as usize, icc.len(), "the size field is the size");
        assert_eq!(&icc[36..40], b"acsp");
        assert_eq!(&icc[12..16], b"mntr");
        assert_eq!(&icc[16..20], b"RGB ");
        let n = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
        let sigs: Vec<&[u8]> = (0..n).map(|i| &icc[132 + i * 12..136 + i * 12]).collect();
        for want in [&b"desc"[..], b"cprt", b"wtpt", b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC", b"bTRC"] {
            assert!(sigs.contains(&want), "missing {}", String::from_utf8_lossy(want));
        }
        for i in 0..n {
            let (off, len) = (
                u32::from_be_bytes(icc[136 + i * 12..140 + i * 12].try_into().unwrap()) as usize,
                u32::from_be_bytes(icc[140 + i * 12..144 + i * 12].try_into().unwrap()) as usize,
            );
            assert!(off % 4 == 0 && off + len <= icc.len(), "tag {i} lies inside the profile");
        }
        // The red primary's Y, as stored, is sRGB's 0.2225.
        let r = (0..n).find(|i| &icc[132 + i * 12..136 + i * 12] == b"rXYZ").unwrap();
        let off = u32::from_be_bytes(icc[136 + r * 12..140 + r * 12].try_into().unwrap()) as usize;
        let y = i32::from_be_bytes(icc[off + 12..off + 16].try_into().unwrap()) as f64 / 65536.0;
        assert!((y - 0.2225).abs() < 0.0005, "{y}");
    }

    /// Writes the profile and a sample JPEG to the folder named by SL_DUMP_EXPORT, to open in
    /// a colour-managed viewer or load with Windows' own ICC reader (a check no test here can make).
    #[test]
    #[ignore = "writes files; run with SL_DUMP_EXPORT=<folder>"]
    fn dump_a_profile_and_a_sample_for_a_viewer() {
        let Ok(dir) = std::env::var("SL_DUMP_EXPORT") else { return };
        std::fs::write(Path::new(&dir).join("srgb.icc"), srgb_icc()).unwrap();
        let (w, h) = (256, 256);
        let rgb: Vec<u8> = (0..w * h).flat_map(|i| [(i % w) as u8, (i / w) as u8, 128]).collect();
        let jpeg = encode_jpeg(&rgb, w, h, 100, &ExportMeta { facts: facts(), flag: 1 }).unwrap();
        std::fs::write(Path::new(&dir).join("sample.jpg"), jpeg).unwrap();
    }

    #[test]
    fn the_jpeg_decodes_carries_its_profile_and_is_444() {
        let (w, h) = (64, 48);
        let jpeg = encode_jpeg(&picture(w, h), w, h, 100, &ExportMeta { facts: facts(), flag: 1 }).unwrap();
        let img = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).expect("decodes");
        assert_eq!((img.width(), img.height()), (w, h));
        let has = |needle: &[u8]| jpeg.windows(needle.len()).any(|win| win == needle);
        assert!(has(b"ICC_PROFILE\0"), "the ICC profile is embedded");
        assert!(has(b"http://ns.adobe.com/xap/1.0/\0") && has(b"xmpDM:pick=\"1\""), "the pick flag is in the XMP");
        // SOF0 (FF C0): the first component's sampling factors are 1x1: 4:4:4.
        let sof = jpeg.windows(2).position(|p| p == [0xFF, 0xC0]).expect("a baseline frame header");
        let comps = jpeg[sof + 9] as usize;
        assert_eq!(comps, 3);
        for c in 0..3 {
            assert_eq!(jpeg[sof + 11 + c * 3], 0x11, "component {c} is not subsampled");
        }
    }

    /// The 8-bit quantisation tables of `jpeg` (DQT segments, FF DB), each as its 64 values.
    fn quant_tables(jpeg: &[u8]) -> Vec<Vec<u8>> {
        let (mut out, mut i) = (Vec::new(), 2);
        while i + 4 <= jpeg.len() && jpeg[i] == 0xFF {
            let (marker, len) = (jpeg[i + 1], u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize);
            if marker == 0xDB {
                let mut at = i + 4;
                while at < i + 2 + len {
                    assert_eq!(jpeg[at] >> 4, 0, "an 8-bit table");
                    out.push(jpeg[at + 1..at + 65].to_vec());
                    at += 65;
                }
            }
            if marker == 0xDA {
                break;
            }
            i += 2 + len;
        }
        out
    }

    #[test]
    fn a_quality_100_file_has_all_ones_quantisation_tables_and_a_lower_one_does_not() {
        let (w, h) = (64, 48);
        let meta = ExportMeta { facts: facts(), flag: 1 };
        let tables = quant_tables(&encode_jpeg(&picture(w, h), w, h, 100, &meta).unwrap());
        assert!(!tables.is_empty(), "the file has quantisation tables");
        assert!(tables.iter().all(|t| t.iter().all(|&q| q == 1)), "quality 100 quantises by one: {tables:?}");
        // The control: the same reader sees a coarser table at 90, so the check can fail.
        let at90 = quant_tables(&encode_jpeg(&picture(w, h), w, h, 90, &meta).unwrap());
        assert!(at90.iter().any(|t| t.iter().any(|&q| q > 1)), "quality 90 is coarser");
    }

    #[test]
    fn the_exif_carries_the_camera_facts_and_orientation_one() {
        let (w, h) = (32, 32);
        let jpeg = encode_jpeg(&picture(w, h), w, h, 100, &ExportMeta { facts: facts(), flag: 0 }).unwrap();
        let exif = exif::Reader::new().read_from_container(&mut std::io::Cursor::new(&jpeg)).expect("EXIF reads back");
        let text = |t: Tag| exif.get_field(t, In::PRIMARY).map(|f| f.display_value().to_string());
        assert_eq!(text(Tag::Make).as_deref(), Some("\"Canon\""));
        assert_eq!(text(Tag::Model).as_deref(), Some("\"Canon EOS R5\""));
        assert_eq!(text(Tag::LensModel).as_deref(), Some("\"RF85mm F1.2 L USM\""));
        assert_eq!(exif.get_field(Tag::Orientation, In::PRIMARY).and_then(|f| f.value.get_uint(0)), Some(1));
        assert_eq!(exif.get_field(Tag::PhotographicSensitivity, In::PRIMARY).and_then(|f| f.value.get_uint(0)), Some(400));
        let rat = |t: Tag| match &exif.get_field(t, In::PRIMARY).unwrap().value {
            Value::Rational(v) => v[0].to_f64(),
            other => panic!("{other:?}"),
        };
        assert!((rat(Tag::ExposureTime) - 1.0 / 200.0).abs() < 1e-9);
        assert!((rat(Tag::FNumber) - 2.8).abs() < 1e-9);
        assert!((rat(Tag::FocalLength) - 85.0).abs() < 1e-9);
        let when = text(Tag::DateTimeOriginal).expect("a capture time");
        assert!(when.starts_with("2023-11-1"), "{when}"); // 14th or 15th, by the zone
    }

    #[test]
    fn a_photo_with_no_facts_still_gets_a_valid_file() {
        let jpeg = encode_jpeg(&picture(16, 16), 16, 16, 100, &ExportMeta::default()).unwrap();
        assert!(image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).is_ok());
        assert!(encode_jpeg(&[0u8; 5], 16, 16, 100, &ExportMeta::default()).is_err(), "a short buffer is refused");
    }

    #[test]
    fn a_name_in_use_is_never_overwritten() {
        let dir = std::env::temp_dir().join(format!("sl-export-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = write_new(&dir, "IMG_1", "jpg", b"first").unwrap();
        let b = write_new(&dir, "IMG_1", "jpg", b"second").unwrap();
        let c = write_new(&dir, "IMG_1", "jpg", b"third").unwrap();
        assert_eq!(a.file_name().unwrap(), "IMG_1.jpg");
        assert_eq!(b.file_name().unwrap(), "IMG_1-2.jpg");
        assert_eq!(c.file_name().unwrap(), "IMG_1-3.jpg");
        assert_eq!(std::fs::read(&a).unwrap(), b"first", "the first file is untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_write_into_a_missing_folder_leaves_nothing_and_fails() {
        let dir = std::env::temp_dir().join(format!("sl-export-missing-{}", std::process::id())).join("nope");
        assert!(write_new(&dir, "IMG_1", "jpg", b"x").is_err());
    }
}

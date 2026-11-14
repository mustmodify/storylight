//! #891 (CAT-40): do JW's cameras write OffsetTimeOriginal, and does ignoring it change anything? Reads EXIF only (never writes an original).
//!
//!   cargo run -p storylight-ingest --release --example offset_probe -- <photos.tsv> <out.tsv>
//!
//! `photos.tsv`: path, camera, captured_at, collection (from the catalog file, read-only). For each photo: the capture time the app stores (the EXIF text read as
//! LOCAL time of this machine), the `OffsetTimeOriginal` the file carries (a raw through rawler as `capture::capture_offset`, anything else through kamadak-exif), and
//! the offset this machine's zone has at that instant. Writes one row per photo and prints the counts.
use chrono::{Local, TimeZone};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use storylight_ingest::capture;

fn offset_secs(s: &str) -> Option<i32> {
    let s = s.trim().trim_matches('"');
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    let (h, m) = rest.split_once(':')?;
    Some(sign * (h.parse::<i32>().ok()? * 3600 + m.parse::<i32>().ok()? * 60))
}

fn jpeg_offset(p: &std::path::Path) -> Option<String> {
    let f = std::fs::File::open(p).ok()?;
    let mut r = std::io::BufReader::new(f);
    let ex = exif::Reader::new().read_from_container(&mut r).ok()?;
    for tag in [exif::Tag::OffsetTimeOriginal, exif::Tag::OffsetTime] {
        if let Some(f) = ex.get_field(tag, exif::In::PRIMARY) {
            return Some(f.display_value().to_string().trim().trim_matches('"').to_string());
        }
    }
    None
}

fn main() -> anyhow::Result<()> {
    let mut a = std::env::args().skip(1);
    let list = a.next().expect("photos.tsv");
    let out_path = a.next().expect("out.tsv");
    let rows: Vec<Vec<String>> = std::io::BufReader::new(std::fs::File::open(list)?)
        .lines()
        .skip(1)
        .map(|l| l.map(|l| l.split('\t').map(str::to_string).collect()))
        .collect::<Result<_, _>>()?;
    let mut out = std::io::BufWriter::new(std::fs::File::create(&out_path)?);
    writeln!(out, "path\tcamera\tcollection\tcaptured_at\ttag\ttag_secs\tlocal_secs\tmatches_local")?;
    let mut by_cam: BTreeMap<String, [usize; 4]> = BTreeMap::new(); // photos, with the tag, tag == local, tag != local
    for (n, r) in rows.iter().enumerate() {
        let (path, cam, cap, coll) = (&r[0], &r[1], &r[2], &r[3]);
        let p = std::path::Path::new(path);
        let raw = storylight_ingest::is_raw_path(p);
        let tag = if raw { capture::capture_offset(p) } else { jpeg_offset(p) };
        let epoch: Option<i64> = cap.parse().ok();
        let local = epoch.and_then(|e| Local.timestamp_opt(e, 0).single()).map(|t| t.offset().local_minus_utc());
        let tag_secs = tag.as_deref().and_then(offset_secs);
        let cam_key = if cam.is_empty() { if path.contains("pxl_") { "phone (PXL jpg)".to_string() } else { "(no camera model)".to_string() } } else { cam.clone() };
        let e = by_cam.entry(cam_key).or_default();
        e[0] += 1;
        if tag_secs.is_some() {
            e[1] += 1;
            if tag_secs == local { e[2] += 1 } else { e[3] += 1 }
        }
        writeln!(out, "{path}\t{cam}\t{coll}\t{cap}\t{}\t{}\t{}\t{}", tag.clone().unwrap_or_default(), tag_secs.map(|s| s.to_string()).unwrap_or_default(), local.map(|s| s.to_string()).unwrap_or_default(), if tag_secs.is_some() { (tag_secs == local).to_string() } else { String::new() })?;
        if (n + 1) % 1000 == 0 {
            eprintln!("{} of {}", n + 1, rows.len());
        }
    }
    println!("{:<24} {:>7} {:>9} {:>14} {:>14}", "camera", "photos", "with tag", "tag = machine", "tag differs");
    for (k, v) in &by_cam {
        println!("{k:<24} {:>7} {:>9} {:>14} {:>14}", v[0], v[1], v[2], v[3]);
    }
    Ok(())
}

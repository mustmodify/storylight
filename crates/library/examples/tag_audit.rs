//! Every subject tag of a shoot with the evidence behind it, to measure false positives (todo #640):
//! per frame the tags, each person box (score, share of the frame), each object (class, score, share,
//! and how much of it lies inside a person box), the faces. Prints a tab-separated table.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example tag_audit -- [--every K] [--min 0.3] <folder> [prefix ...]
//!
//! Needs the models (`STORYLIGHT_MODELS`, as the app finds them).

use std::path::PathBuf;

use storylight_library as lib;
use storylight_library::subjects::Rect;

/// The share of `a` that lies inside `b`.
fn inside(a: &Rect, b: &Rect) -> f32 {
    let (w, h) = ((a.x2.min(b.x2) - a.x1.max(b.x1)).max(0.0), (a.y2.min(b.y2) - a.y1.max(b.y1)).max(0.0));
    if a.area() <= 0.0 { 0.0 } else { w * h / a.area() }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut every, mut min) = (1usize, 0.0f32);
    let mut rest = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--every" => every = args.next().unwrap().parse().unwrap(),
            "--min" => min = args.next().unwrap().parse().unwrap(),
            _ => rest.push(a),
        }
    }
    let dir = rest.first().expect("usage: tag_audit [--every K] <dir> [prefix ...]").clone();
    let prefixes: Vec<String> = rest[1..].to_vec();
    if let Err(why) = lib::subjects::availability() {
        eprintln!("detectors not available: {why}");
        std::process::exit(2);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && lib::is_media_path(p))
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            prefixes.is_empty() || prefixes.iter().any(|x| n.starts_with(x.as_str()))
        })
        .collect();
    files.sort();
    let files: Vec<PathBuf> = files.into_iter().step_by(every.max(1)).collect();
    eprintln!("{} frame(s)", files.len());
    println!("frame\ttags\tpersons(score@area%)\tobjects(class score area% inPerson% fFaceInside%)\tfaces(score)");
    for p in &files {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let Some((Some(s), _, _)) = lib::subjects::subjects_probe(&p.to_string_lossy()) else {
            println!("{name}\tnot measured");
            continue;
        };
        let mut tags = lib::subjects::tags_of(&s);
        tags.extend(lib::subjects::object_tags_of(&s));
        let persons: Vec<String> = s.persons.iter().map(|q| format!("{:.2}@{:.1}", q.score, q.rect.area() * 100.0)).collect();
        let objects: Vec<String> = s
            .objects
            .iter()
            .filter(|o| o.score >= min)
            .map(|o| {
                let inp = s.persons.iter().map(|q| inside(&o.rect, &q.rect)).fold(0.0f32, f32::max);
                // How much of the nearest face lies inside this object's box.
                let face_in = s.faces.iter().map(|f| inside(&f.rect, &o.rect)).fold(0.0f32, f32::max);
                format!("{} {:.2} {:.1} {:.0} f{:.0}", o.class, o.score, o.rect.area() * 100.0, inp * 100.0, face_in * 100.0)
            })
            .collect();
        let faces: Vec<String> = s.faces.iter().map(|f| format!("{:.2}", f.score)).collect();
        println!("{name}\t{}\t{}\t{}\t{}", tags.join(","), persons.join(" "), objects.join("; "), faces.join(" "));
    }
}

//! Blown-area numbers for named frames, and what the measure costs.
//!
//! Usage:
//!   cargo run -p storylight-library --example blown_probe -- "E:/Photography/2026/Some Shoot" _T1A9103 _T1A9133
//! Frame names are matched as prefixes of the file name. With no names, every
//! media file in the folder is measured and a summary of the cost is printed.

use storylight_library as lib;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: blown_probe <dir> [name-prefix ...]");
    let names: Vec<String> = args.collect();
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && lib::is_media_path(p))
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            names.is_empty() || names.iter().any(|x| n.starts_with(x.as_str()))
        })
        .collect();
    files.sort();
    println!("{:<18} {:>8} {:>10} {:>9} {:>11} | {:>9} {:>9} {:>9}", "file", "blown%", "largest%", "near%", "nearlarg%", "decode ms", "resize ms", "blown ms");
    let (mut dec, mut rsz, mut blo, mut n) = (0.0, 0.0, 0.0, 0);
    for p in &files {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        match lib::blown_probe(&p.to_string_lossy()) {
            Some((a, d, r, b)) => {
                println!(
                    "{:<18} {:>8.3} {:>10.3} {:>9.3} {:>11.3} | {:>9.0} {:>9.0} {:>9.2}",
                    name,
                    a.blown * 100.0,
                    a.largest_blown * 100.0,
                    a.near_white * 100.0,
                    a.largest_near_white * 100.0,
                    d,
                    r,
                    b
                );
                dec += d;
                rsz += r;
                blo += b;
                n += 1;
            }
            None => println!("{name:<18} could not be decoded"),
        }
    }
    if n > 0 {
        println!("\n{n} frames: decode {:.0} ms, resize {:.0} ms, blown_of {:.2} ms per frame", dec / n as f64, rsz / n as f64, blo / n as f64);
    }
}

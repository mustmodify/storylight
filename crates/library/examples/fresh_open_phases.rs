//! What a first open of a never-opened collection asks of the disk, pass by pass (#186): the camera-facts
//! (EXIF) pass, the grouping scan, then the analysis chore, run one after another over the same folder with
//! fresh analysis caches, each with its wall time and a wall-clock stamp at its start and end, so a disk
//! counter sampled at the same time (see the bash that runs it) can say how many bytes each one pulled off
//! the drive. Read only on the source folder.
//!
//!   cargo run --release -p storylight-library --example fresh_open_phases -- <folder> [exif,scan,analysis]

use std::collections::HashSet;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

use storylight_library as lib;

fn stamp() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    format!("{}.{:03}", t.as_secs(), t.subsec_millis())
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: fresh_open_phases <folder> [exif,scan,analysis]");
    let phases: Vec<String> = args.next().unwrap_or_else(|| "exif,scan,analysis".into()).split(',').map(str::to_string).collect();
    let root = std::env::temp_dir().join(format!("sl-fresh-open-{}", std::process::id()));
    let cache = root.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::env::set_var("LOCALAPPDATA", &cache);
    for ph in &phases {
        let t = Instant::now();
        println!("START {ph} {}", stamp());
        let n = match ph.as_str() {
            "exif" => lib::read_exif_under(&dir, &HashSet::new()).len(),
            "scan" => {
                let counter = AtomicUsize::new(0);
                let buf = lib::ScanBuffer::default();
                lib::scan_collection_into(&dir, lib::StackingParams::default(), &counter, &buf, &HashSet::new())
                    .map(|g| g.iter().map(|x| x.frames.len()).sum())
                    .unwrap_or(0)
            }
            "analysis" => lib::analyse_folder(&dir),
            p => panic!("unknown phase {p}"),
        };
        println!("END   {ph} {} {n} frames in {:.1} s", stamp(), t.elapsed().as_secs_f64());
    }
    // Only the folder this probe made.
    assert!(root.starts_with(std::env::temp_dir()) && root.to_string_lossy().contains("sl-fresh-open"));
    let _ = std::fs::remove_dir_all(&root);
}

//! What one `ingest_destination` call costs the backend (#574 IMP-30): the
//! settings read from the catalog plus `destination_for`, per call, and each part
//! alone. The UI asks once per un-imported event on every render of the Import
//! screen, so the cost that matters is this times the number of events (tens).
//!
//!   cargo run -p storylight-catalog --release --example destination_cost
//!
//! The IPC hop to the webview is not measured here: it is the same for every
//! command and is the app's own command timing (docs/design/command-timing.md).
use std::time::Instant;
use storylight_catalog::Catalog;
use storylight_ingest as ing;

fn main() {
    let dir = std::env::temp_dir().join(format!("sl-destination-cost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cat = Catalog::open_at(&dir.join("t.slcat"), None).unwrap().0;
    cat.save_settings(&ing::Settings {
        folders: Some(vec![storylight_ingest::MediaResource::at("E:\\Photography\\2026")]),
        folder_template: "{name}".into(),
        ..Default::default()
    })
    .unwrap();

    const N: u32 = 20_000;
    let report = |what: &str, f: &mut dyn FnMut()| {
        for _ in 0..200 {
            f(); // warm
        }
        let t = Instant::now();
        for _ in 0..N {
            f();
        }
        let us = t.elapsed().as_secs_f64() * 1e6 / N as f64;
        println!("{what:<44} {us:>9.2} us per call  ({:.4} ms)", us / 1000.0);
    };
    let settings = cat.settings();
    report("catalog.settings() (sqlite read + json)", &mut || {
        std::hint::black_box(cat.settings());
    });
    report("destination_for alone", &mut || {
        std::hint::black_box(ing::destination_for(&settings, "Morning Hike", "2026-07-30 05:41:12"));
    });
    report("ingest_destination body (both)", &mut || {
        std::hint::black_box(
            ing::destination_for(&cat.settings(), "Morning Hike", "2026-07-30 05:41:12")
                .to_string_lossy()
                .into_owned(),
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

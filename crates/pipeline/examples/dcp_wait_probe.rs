//! #346: what a photo open waits for when its stored edit names a DCP profile. Read only on Adobe's profiles; the
//! index cache goes to a throwaway folder, never the app's.
//!
//!   cargo run -p storylight-pipeline --example dcp_wait_probe -- index|direct [model]
//!
//! `index-cold` / `index`: `dcp::for_camera`, what a named profile waited on: `index-cold` first removes the throwaway
//! cache (the full parse of every profile, as after a Lightroom update), `index` reads the cache a run wrote (as after
//! a launch). `direct`: `dcp::adobe_standard_direct`, the one file read the default profile takes, and reading the profile.

use storylight_pipeline::dcp;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("index");
    let model = args.get(2).cloned().unwrap_or_else(|| "Canon EOS R5".to_string());
    let scratch = std::env::temp_dir().join("sl-dcp-wait-probe");
    std::fs::create_dir_all(&scratch).unwrap();
    std::env::set_var("LOCALAPPDATA", &scratch);
    if mode == "index-cold" {
        // The throwaway cache only (never the app's): no cache, so the whole install is parsed.
        let _ = std::fs::remove_file(scratch.join("Storylight").join("dcp-index.tsv"));
    }
    let t = std::time::Instant::now();
    match mode {
        "index" | "index-cold" => {
            let found = dcp::for_camera(&model);
            println!("index   {:>7.0} ms   {} profiles for {model}", t.elapsed().as_secs_f64() * 1000.0, found.len());
        }
        "direct" => {
            let p = dcp::adobe_standard_direct(&model);
            let find_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t2 = std::time::Instant::now();
            let ok = p.as_ref().and_then(|p| dcp::read(p).ok()).is_some();
            println!("direct  {find_ms:>7.1} ms to find, {:>5.1} ms to read it ({})", t2.elapsed().as_secs_f64() * 1000.0, if ok { "read" } else { "not found" });
        }
        other => panic!("unknown mode {other}"),
    }
}

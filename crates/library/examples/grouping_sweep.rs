//! Tune grouping thresholds against a real collection.
//!
//! cargo run -p storylight-library --example grouping_sweep -- "<folder>"

use storylight_library::{scan_collection, GroupingParams};

fn main() -> anyhow::Result<()> {
    let dir = std::env::args().nth(1).expect("usage: grouping_sweep <folder>");
    println!("{:>6}  {:>9}  {:>7}  {:>7}  {:>8}", "thresh", "groupings", "median", "largest", "singles");
    for max_distance in [8, 12, 16, 18, 22, 26, 30] {
        let groups = scan_collection(
            &dir,
            GroupingParams { gap_secs: 120, max_distance },
        )?;
        let mut sizes: Vec<usize> = groups.iter().map(|g| g.count).collect();
        sizes.sort_unstable();
        let median = sizes.get(sizes.len() / 2).copied().unwrap_or(0);
        let largest = sizes.last().copied().unwrap_or(0);
        let singles = sizes.iter().filter(|s| **s == 1).count();
        println!(
            "{max_distance:>6}  {:>9}  {median:>7}  {largest:>7}  {singles:>8}",
            groups.len()
        );
    }
    Ok(())
}

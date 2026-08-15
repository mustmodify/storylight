//! cargo run -p storylight-library --example quality_check -- "<dir>"
use storylight_library::collection_quality;
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let q = collection_quality(&dir);
    let mut hist = [0u32; 5];
    for (_, fq) in &q { hist[(fq.score.round() as usize).min(4)] += 1; }
    println!("scored {} frames — 0:{} 1:{} 2:{} 3:{} 4:{} (0 worst .. 4 best, rounded)",
        q.len(), hist[0], hist[1], hist[2], hist[3], hist[4]);
    for f in ["_T1A7569.CR3","_T1A7570.CR3","_T1A7670.CR3","_T1A7671.CR3","_T1A7675.CR3","_T1A7699.CR3",
              "_T1A7571.CR3","_T1A7673.CR3","_T1A7674.CR3"] {
        if let Some(fq) = q.get(f) { println!("  {f}: {}", fq.score); }
    }
}

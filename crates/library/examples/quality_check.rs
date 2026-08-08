//! cargo run -p storylight-library --example quality_check -- "<dir>"
use storylight_library::collection_quality;
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let q = collection_quality(&dir);
    let mut hist = [0u32; 6];
    for (_, fq) in &q { hist[fq.score as usize] += 1; }
    println!("scored {} frames — 1:{} 2:{} 3:{} 4:{} 5:{}",
        q.len(), hist[1], hist[2], hist[3], hist[4], hist[5]);
    for f in ["_T1A7569.CR3","_T1A7570.CR3","_T1A7670.CR3","_T1A7671.CR3","_T1A7675.CR3","_T1A7699.CR3",
              "_T1A7571.CR3","_T1A7673.CR3","_T1A7674.CR3"] {
        if let Some(fq) = q.get(f) { println!("  {f}: {}", fq.score); }
    }
}

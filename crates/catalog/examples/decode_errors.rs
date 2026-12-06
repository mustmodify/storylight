//! Dump every recorded decode failure: cargo run -p storylight-catalog --example decode_errors
fn main() -> anyhow::Result<()> {
    let (cat, _) = storylight_catalog::Catalog::open_default_real()?;
    let rows = cat.decode_errors_all()?;
    println!("{} recorded decode failures", rows.len());
    for (p, e) in rows.iter().take(10) {
        println!("  {p}  ->  {e}");
    }
    Ok(())
}

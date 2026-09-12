//! Stamps the build time into the server's version (`DEVMCP_BUILT`), so an
//! installed copy that is older than the source is visible in its handshake.

fn main() {
    // Rebuilt whenever the sources change, so the stamp is when they last did.
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=tools.json");
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    println!("cargo:rustc-env=DEVMCP_BUILT={}", utc(secs));
}

/// `YYYY-MM-DD HH:MM UTC` from unix seconds (civil-from-days, no dependency).
fn utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rem / 3600, rem % 3600 / 60)
}

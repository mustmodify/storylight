//! #1030: does the idle-class reading track a build's real share, and what does one reading cost?
//!
//! Run it through the build script: `build.ps1 run --release -p storylight-metrics --example idle_class`.
//!
//! Phase 1 (10 s): the machine alone; each second the whole machine's busy share (GetSystemTimes) and the idle-class reading.
//! Phase 2 (30 s): burner processes in the idle class (this program started again as `burn <ms>`), a few every second, each living
//! 400 to 1500 ms like a compiler process, 6 at a time. Phase 3 (10 s): the machine alone again.
//! Per second it prints: machine busy %, idle-class reading %, and the burners' true share (each burner reports the CPU time it used
//! on exit through its stdout, so the true figure counts processes the walk never saw).
//! Also the time of one walk (median and max of 40). Read-only; the burners only spin.
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use storylight_metrics::idle_class::IdleClassProbe;

#[cfg(windows)]
fn creation_idle(c: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    c.creation_flags(0x40) // IDLE_PRIORITY_CLASS
}

#[cfg(windows)]
fn system_busy() -> (u64, u64) {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetSystemTimes;
    let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: three live FILETIME out-parameters.
    unsafe { GetSystemTimes(Some(&mut i), Some(&mut k), Some(&mut u)).unwrap() };
    let ft = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    (ft(i), ft(k) + ft(u)) // (idle, kernel+user; kernel includes idle)
}

#[cfg(windows)]
fn own_cpu_100ns() -> u64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: the pseudo-handle needs no closing; four live out-parameters.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).unwrap() };
    let ft = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    ft(k) + ft(u)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("burn") {
        let ms: u64 = args[2].parse().unwrap();
        let t = Instant::now();
        let mut x = 1u64;
        while t.elapsed() < Duration::from_millis(ms) {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        }
        std::hint::black_box(x);
        println!("{}", own_cpu_100ns());
        return;
    }
    let n_cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut probe = IdleClassProbe::new();
    let _ = probe.read();
    let mut times = Vec::new();
    for _ in 0..40 {
        let t = Instant::now();
        let _ = probe.read();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("one walk: median {:.2} ms, max {:.2} ms (40)", times[times.len() / 2], times[times.len() - 1]);

    let exe = std::env::current_exe().unwrap();
    let mut running: Vec<std::process::Child> = Vec::new();
    let mut truth_100ns: u64 = 0;
    let mut seen_total = 0.0f64;
    let mut true_total = 0.0f64;
    println!("sec phase busy% idle_reading% true_share%");
    let (mut prev_idle, mut prev_all) = system_busy();
    for sec in 0..50 {
        let phase = if sec < 10 { "alone" } else if sec < 40 { "burn" } else { "alone" };
        let tick = Instant::now();
        // keep 6 burners going in the burn phase; harvest those that ended
        let mut still = Vec::new();
        for mut c in running.drain(..) {
            match c.try_wait().unwrap() {
                Some(_) => {
                    let mut s = String::new();
                    c.stdout.take().unwrap().read_to_string(&mut s).unwrap();
                    truth_100ns += s.trim().parse::<u64>().unwrap_or(0);
                }
                None => still.push(c),
            }
        }
        running = still;
        let mut spawn_at = Instant::now();
        while phase == "burn" && tick.elapsed() < Duration::from_millis(1000) {
            if running.len() < 6 {
                let ms = 400 + (sec as u64 * 37 + running.len() as u64 * 211) % 1100;
                let mut cmd = Command::new(&exe);
                cmd.args(["burn", &ms.to_string()]).stdout(Stdio::piped());
                running.push(creation_idle(&mut cmd).spawn().unwrap());
                spawn_at = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = spawn_at;
        let left = Duration::from_millis(1000).saturating_sub(tick.elapsed());
        std::thread::sleep(left);
        let (idle, all) = system_busy();
        let busy = 100.0 - (idle - prev_idle) as f64 / (all - prev_all).max(1) as f64 * 100.0;
        (prev_idle, prev_all) = (idle, all);
        let reading = probe.read().unwrap_or(0.0);
        let true_now = truth_100ns as f64 / 1e7 / (tick.elapsed().as_secs_f64() * n_cpus as f64) * 100.0;
        true_total += true_now; // true share per second is only known as each burner ends: totals are compared below
        seen_total += reading as f64;
        truth_100ns = 0;
        println!("{sec:>3} {phase:<5} {busy:>6.1} {reading:>6.1} {true_now:>6.1}");
    }
    for mut c in running {
        let _ = c.wait();
    }
    println!("sum over the run: reading {seen_total:.1}, true {true_total:.1} (percent-seconds); seen/true = {:.2}", seen_total / true_total.max(0.001));
}

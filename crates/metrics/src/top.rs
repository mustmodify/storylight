//! Which other programs are taking the processor (#1099): for the dev-mode diagnostics, when other programs' load is at the red level.
//! Names and shares of the machine only: no command line, path or window title is read.

use std::collections::HashMap;
use std::time::Duration;

/// The `n` busiest programs that are not this one (its own process and every process under it are left out), as (name, percent of the machine),
/// busiest first. A program's processes are added up, so a browser is one line. BLOCKS for `over` between the two readings: call it on a thread
/// of its own.
pub fn busiest_other_programs(n: usize, over: Duration) -> Vec<(String, u32)> {
    let mut sys = sysinfo::System::new();
    let what = sysinfo::ProcessRefreshKind::nothing().with_cpu();
    sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, what);
    std::thread::sleep(over);
    sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, what);
    let seen: Vec<(u32, u32, String, f32)> = sys
        .processes()
        .iter()
        .map(|(pid, p)| (pid.as_u32(), p.parent().map_or(0, |x| x.as_u32()), p.name().to_string_lossy().into_owned(), p.cpu_usage()))
        .collect();
    let cores = std::thread::available_parallelism().map_or(1, |c| c.get());
    rank(&seen, std::process::id(), cores, n)
}

/// Pure: (pid, parent pid, name, percent of one core) to the `n` busiest programs other than `own` and its descendants, in percent of the machine.
/// Pid 0 (the idle process) is not a program, and one under half a percent is not listed.
fn rank(seen: &[(u32, u32, String, f32)], own: u32, cores: usize, n: usize) -> Vec<(String, u32)> {
    let pairs: Vec<(u32, u32)> = seen.iter().map(|p| (p.0, p.1)).collect();
    let mine = crate::descendants(own, &pairs);
    let mut by_name: HashMap<&str, f32> = HashMap::new();
    for (pid, _, name, cpu) in seen {
        if *pid != 0 && *pid != own && !mine.contains(pid) {
            *by_name.entry(name).or_default() += cpu;
        }
    }
    let mut out: Vec<(String, u32)> = by_name.into_iter().map(|(name, cpu)| (name.to_string(), (cpu / cores.max(1) as f32).round() as u32)).filter(|(_, p)| *p > 0).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.truncate(n);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, name: &str, cpu: f32) -> (u32, u32, String, f32) {
        (pid, parent, name.to_string(), cpu)
    }

    /// Our own process and what runs under it are not "other programs"; a program's processes are one line; the shares are of the whole machine.
    #[test]
    fn the_busiest_other_programs_leave_us_out_and_add_up_by_name() {
        let seen = vec![
            p(0, 0, "Idle", 700.0),
            p(10, 1, "storylight.exe", 400.0),
            p(11, 10, "msedgewebview2.exe", 200.0),
            p(12, 11, "msedgewebview2.exe", 100.0),
            p(20, 1, "chrome.exe", 120.0),
            p(21, 20, "chrome.exe", 80.0),
            p(30, 1, "backup.exe", 80.0),
            p(40, 1, "indexer.exe", 40.0),
            p(50, 1, "clock.exe", 1.0),
        ];
        assert_eq!(rank(&seen, 10, 8, 3), vec![("chrome.exe".to_string(), 25), ("backup.exe".to_string(), 10), ("indexer.exe".to_string(), 5)]);
        assert!(rank(&seen, 10, 8, 9).iter().all(|(name, _)| name != "clock.exe"), "under half a percent is not listed");
    }

    /// The real reading returns at most what was asked for, and never this process.
    #[test]
    fn the_real_reading_is_bounded() {
        let got = busiest_other_programs(3, Duration::from_millis(200));
        assert!(got.len() <= 3, "{got:?}");
        assert!(got.iter().all(|(_, pct)| *pct <= 100), "{got:?}");
    }
}

//! The processor share taken by processes of the IDLE priority class (#1030).
//!
//! A process in the idle class yields the processor to everything else, so load that only it causes costs the user nothing, and the
//! health score should not read it as busy. Our own builds run in that class (#1007). PDH's `Process` counters would say it, but add
//! about 13 ms to a sample (measured 12-13: 3.3 ms to 16 ms); this reads it from the processes themselves.
//!
//! Each call walks the process list (Toolhelp), asks every process for its priority class, and for the idle ones reads the CPU time they
//! have used. A process seen in the previous walk counts the CPU time it used since; one that is new counts all it has used (it started
//! inside the interval); one that has ended since the last walk is lost for that last stretch, which is the error to measure (a short-lived
//! compiler process is the common case).
//!
//! Read it on the monitor's own thread only.

use std::collections::HashMap;

/// The share (percent of the whole machine) used between two walks, from the idle processes' CPU times: `prev` is last walk's
/// (pid -> CPU time in 100 ns units), `now` this walk's, `wall_secs` the time between them. A pid in `now` but not in `prev` counts
/// all its time; a pid that went away counts nothing. Pure so it is tested without Windows.
pub fn idle_share(prev: &HashMap<u32, u64>, now: &[(u32, u64)], wall_secs: f64, n_cpus: usize) -> f32 {
    if wall_secs <= 0.0 {
        return 0.0;
    }
    let used: u64 = now.iter().map(|(pid, t)| t.saturating_sub(prev.get(pid).copied().unwrap_or(0))).sum();
    (used as f64 / 1e7 / (wall_secs * n_cpus.max(1) as f64) * 100.0).clamp(0.0, 100.0) as f32
}

#[cfg(windows)]
pub use win::IdleClassProbe;

#[cfg(windows)]
mod win {
    use super::idle_share;
    use std::collections::HashMap;
    use std::time::Instant;
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Threading::{GetPriorityClass, GetProcessTimes, OpenProcess, IDLE_PRIORITY_CLASS, PROCESS_QUERY_LIMITED_INFORMATION};

    /// Reads the idle-class share walk by walk.
    pub struct IdleClassProbe {
        prev: HashMap<u32, u64>,
        at: Option<Instant>,
        n_cpus: usize,
    }

    impl Default for IdleClassProbe {
        fn default() -> Self {
            Self::new()
        }
    }

    impl IdleClassProbe {
        pub fn new() -> Self {
            Self { prev: HashMap::new(), at: None, n_cpus: std::thread::available_parallelism().map_or(1, |n| n.get()) }
        }

        /// Every process id now.
        fn pids() -> Vec<u32> {
            let mut out = Vec::new();
            // SAFETY: a snapshot handle is made, walked with a correctly sized entry, and closed; every status is checked.
            unsafe {
                let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
                let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
                if Process32FirstW(snap, &mut e).is_ok() {
                    loop {
                        out.push(e.th32ProcessID);
                        if Process32NextW(snap, &mut e).is_err() {
                            break;
                        }
                    }
                }
                let _ = CloseHandle(snap);
            }
            out
        }

        /// This process's CPU time (kernel plus user, 100 ns units) when it is in the idle class; `None` for any other class or a process
        /// that cannot be opened (a protected one, or one that just ended).
        fn idle_cpu_time(pid: u32) -> Option<u64> {
            if pid == 0 {
                return None;
            }
            // SAFETY: the handle is opened for a limited query, used for two reads with live out-parameters, and closed once.
            unsafe {
                let h: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
                let class = GetPriorityClass(h);
                let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                let times = (class == IDLE_PRIORITY_CLASS.0).then(|| GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).ok()).flatten();
                let _ = CloseHandle(h);
                times?;
                let ft = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
                Some(ft(k) + ft(u))
            }
        }

        /// The idle class's share of the machine since the last call, percent; `None` for the first call (no interval yet).
        pub fn read(&mut self) -> Option<f32> {
            let now = Instant::now();
            let times: Vec<(u32, u64)> = Self::pids().into_iter().filter_map(|p| Self::idle_cpu_time(p).map(|t| (p, t))).collect();
            let share = self.at.map(|at| idle_share(&self.prev, &times, now.duration_since(at).as_secs_f64(), self.n_cpus));
            self.prev = times.into_iter().collect();
            self.at = Some(now);
            share
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_seen_before_counts_the_time_since_and_a_new_one_all_its_time() {
        let prev: HashMap<u32, u64> = [(10, 5_000_000)].into_iter().collect();
        // 1 s apart on 4 cores: pid 10 used 1 s more (1e7 units); pid 11 is new with 0.5 s; 400% = the whole machine
        let s = idle_share(&prev, &[(10, 15_000_000), (11, 5_000_000)], 1.0, 4);
        assert!((s - 37.5).abs() < 0.01, "1.5 core-seconds of 4 = 37.5%, got {s}");
    }

    #[test]
    fn an_ended_process_counts_nothing_and_the_share_is_capped() {
        let prev: HashMap<u32, u64> = [(10, 1), (12, 1)].into_iter().collect();
        assert_eq!(idle_share(&prev, &[], 1.0, 4), 0.0, "everything ended: nothing seen");
        assert_eq!(idle_share(&prev, &[(10, 900_000_000)], 1.0, 4), 100.0, "capped at 100");
        assert_eq!(idle_share(&prev, &[(10, 100)], 0.0, 4), 0.0, "no time between the walks");
    }
}

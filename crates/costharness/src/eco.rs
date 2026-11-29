//! Windows' own throttling of a process (#1002): "Efficiency mode" is EcoQoS power throttling plus an idle base priority. If it reaches the
//! harness or its burner child, every number is measured throttled, which JW's Storylight is not. This reads the state (recorded in run.json) and
//! turns it off for this process only (the harness's own, nothing else): execution-speed throttling explicitly off, normal priority.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcState {
    /// `GetPriorityClass`: 0x20 normal, 0x40 idle, 0x4000 below normal.
    pub priority_class: u32,
    /// `PROCESS_POWER_THROTTLING_STATE.ControlMask` and `.StateMask` (bit 1 = EXECUTION_SPEED): control 0 = the system decides.
    pub control: u32,
    pub state: u32,
}

impl ProcState {
    /// Throttled by policy (execution speed controlled and on) or at idle priority: what Task Manager shows as Efficiency mode.
    pub fn throttled(&self) -> bool {
        (self.control & 1 != 0 && self.state & 1 != 0) || self.priority_class == 0x40
    }
}

/// How many processes with this image name are running now (a read-only `tasklist`): other sessions' background loops are noise in a run.
pub fn process_count(image: &str) -> usize {
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {image}"), "/NH"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().matches(&image.to_lowercase()).count())
        .unwrap_or(0)
}

#[cfg(windows)]
pub fn read() -> Option<ProcState> {
    use windows::Win32::System::Threading::*;
    unsafe {
        let h = GetCurrentProcess();
        let mut s = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ..Default::default() };
        GetProcessInformation(h, ProcessPowerThrottling, &mut s as *mut _ as *mut _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32).ok()?;
        Some(ProcState { priority_class: GetPriorityClass(h), control: s.ControlMask, state: s.StateMask })
    }
}

/// Opt this process out: execution speed throttling off (control set, state clear), normal priority class.
#[cfg(windows)]
pub fn opt_out() {
    use windows::Win32::System::Threading::*;
    unsafe {
        let h = GetCurrentProcess();
        let s = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 };
        let _ = SetProcessInformation(h, ProcessPowerThrottling, &s as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32);
        let _ = SetPriorityClass(h, NORMAL_PRIORITY_CLASS);
    }
}

#[cfg(not(windows))]
pub fn read() -> Option<ProcState> {
    None
}
#[cfg(not(windows))]
pub fn opt_out() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn efficiency_mode_is_execution_speed_throttling_on_or_idle_priority() {
        assert!(!ProcState { priority_class: 0x20, control: 0, state: 0 }.throttled());
        assert!(ProcState { priority_class: 0x20, control: 1, state: 1 }.throttled());
        assert!(!ProcState { priority_class: 0x20, control: 1, state: 0 }.throttled(), "explicitly opted out");
        assert!(ProcState { priority_class: 0x40, control: 0, state: 0 }.throttled());
    }

    #[cfg(windows)]
    #[test]
    fn after_opting_out_this_process_is_not_throttled_and_runs_at_normal_priority() {
        opt_out();
        let s = read().expect("readable");
        assert!(!s.throttled(), "{s:?}");
        assert_eq!(s.priority_class, 0x20);
        assert_eq!(s.control & 1, 1, "the opt-out is explicit, not left to the system");
    }
}

//! The load for the "during a build" condition (#980): a REAL build, started by the command the user gives (`--build-cmd`), looped for as
//! long as the steps need it. The harness starts it and only ever stops what it started: the one process it spawned and that process's
//! own children. The command is meant to be the build script building a scratch worktree, run under the lease the user already holds
//! (docs/cost-harness.md).

use std::process::{Child, Command, Stdio};

pub struct BuildLoad {
    child: Child,
}

impl BuildLoad {
    /// Run `cmd` in PowerShell, again and again, until [`BuildLoad::stop`].
    pub fn start(cmd: &str) -> anyhow::Result<BuildLoad> {
        let child = Command::new("powershell")
            .args(["-NoProfile", "-Command", &format!("while ($true) {{ {cmd} }}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(BuildLoad { child })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Stop it and everything it started.
    pub fn stop(self) {
        drop(self);
    }
}

impl Drop for BuildLoad {
    /// Also when a run ends early by an error or a panic: the load never outlives the harness. Only the one process this started and its own
    /// children, by its id, nothing else.
    fn drop(&mut self) {
        let _ = Command::new("taskkill").args(["/PID", &self.child.id().to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alive(pid: u32) -> bool {
        let out = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    }

    #[test]
    fn a_started_load_runs_until_stopped_and_stop_ends_it() {
        let load = BuildLoad::start("Start-Sleep -Seconds 1").unwrap();
        let pid = load.pid();
        std::thread::sleep(std::time::Duration::from_millis(2500));
        assert!(alive(pid), "the command is looped: it is still running after the first pass ended");
        load.stop();
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!alive(pid), "stopped");
    }
}

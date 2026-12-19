//! The command line (#980). Usage is printed by `--help` and written in docs/cost-harness.md.

use std::path::PathBuf;

pub const USAGE: &str = "cost_harness: how much 1,000 of each kind of work slows the machine (#980)

  scripts\\build.ps1 run --release -p storylight-costharness -- [options]

  --photos <dir>        a folder of photos, read only (needed by every kind but the fake one)
  --kinds a,b,c         which kinds to run (default: all); --list names them
  --runs <n>            runs per kind and condition (default 5)
  --items <n>           items per run (default 1000)
  --baseline-secs <n>   how long a probe-only run lasts (default 20)
  --build-cmd <cmd>     the command that is the build load, looped in PowerShell while the build-condition steps run;
                        without it only the idle condition is measured
  --red-cmd <cmd>       the load for the red condition (#1002), looped like --build-cmd; a run's red steps are labelled red
                        only if its probe-only baseline read red on the processor (else \"notred\")
  --red-burners <n>     shorthand for --red-cmd: n CPU burner threads in a child process of this program (see docs/cost-harness.md)
  --out <dir>           where results go (default a folder in the temp directory); a dated folder is made inside
  --priority <p>        normal | below-normal | lowest: the priority the kinds' workers run at (default lowest, as the app's chore pool does)
  --frame-priority <p>  normal | above-normal: the thread priority of the frame probes (CPU and GPU reference frame; default normal, #1006)
  --normal-workers <n>  the first n workers of every kind run at normal priority, the rest at --priority (default 0)
  --run-offset <n>      number this run's runs from n (default 0): a later chunk of one long measurement reads other photos
                        than the earlier chunk and carries on the kinds' rotation
  --merge a,b,c         no run: read the results.csv of these result folders and write one merged tables.md, run.json and
                        results.csv into a new folder under --out
  --quick               a smoke run: 2 runs of 100 items, 8 s baselines (explicit options still win)
  --selftest            run the harness on its own fake kind, no photos
  --list                list the kinds
  --help";

/// The thread priority of the kinds' workers: the app's chore pool runs at the lowest; its decoders at below normal (`lower_current_thread_priority`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Lowest,
    BelowNormal,
    Normal,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub photos: Option<PathBuf>,
    pub kinds: Vec<String>,
    pub runs: usize,
    pub items: usize,
    pub baseline_secs: u64,
    pub build_cmd: Option<String>,
    pub red_cmd: Option<String>,
    pub out: PathBuf,
    pub selftest: bool,
    pub list: bool,
    /// Run the workers at the priority the app's chore pool runs at (the lowest). `--priority normal` turns it off.
    pub priority: Priority,
    /// Run the frame probes' threads above normal (`--frame-priority above-normal`): does a frame thread escape red? (#1006)
    pub frame_above_normal: bool,
    /// The first N workers of every kind run at normal priority whatever --priority says.
    pub normal_workers: usize,
    /// The run numbers start here (see `--run-offset`).
    pub run_offset: usize,
    /// Result folders to merge instead of running anything.
    pub merge: Vec<PathBuf>,
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    let mut red_cmd: Option<String> = None;
    let (mut photos, mut kinds, mut build_cmd, mut out) = (None, Vec::new(), None, std::env::temp_dir().join("storylight-costharness"));
    let (mut runs, mut items, mut baseline) = (None, None, None);
    let (mut quick, mut selftest, mut list) = (false, false, false);
    let mut priority = Priority::Lowest;
    let mut frame_above_normal = false;
    let mut normal_workers = 0usize;
    let (mut run_offset, mut merge) = (0usize, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |flag: &str| it.next().cloned().ok_or_else(|| format!("{flag} needs a value"));
        let number = |flag: &str, v: String| v.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| format!("{flag} needs a whole number above 0, got {v:?}"));
        match a.as_str() {
            "--help" | "-h" => return Err(USAGE.into()),
            "--photos" => photos = Some(PathBuf::from(value(a)?)),
            "--kinds" => kinds = value(a)?.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            "--runs" => runs = Some(number(a, value(a)?)?),
            "--items" => items = Some(number(a, value(a)?)?),
            "--baseline-secs" => baseline = Some(number(a, value(a)?)? as u64),
            "--build-cmd" => build_cmd = Some(value(a)?),
            "--red-cmd" => red_cmd = Some(value(a)?),
            "--red-burners" => {
                let n = number(a, value(a)?)?;
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                red_cmd = Some(format!("& '{}' --burn {n} 600", exe.display()));
            }
            "--normal-workers" => normal_workers = value(a)?.parse::<usize>().map_err(|_| format!("{a} needs a whole number"))?,
            "--out" => out = PathBuf::from(value(a)?),
            "--priority" => {
                priority = match value(a)?.as_str() {
                    "lowest" => Priority::Lowest,
                    "below-normal" => Priority::BelowNormal,
                    "normal" => Priority::Normal,
                    other => return Err(format!("{a} is normal, below-normal or lowest, got {other:?}")),
                }
            }
            "--frame-priority" => {
                frame_above_normal = match value(a)?.as_str() {
                    "normal" => false,
                    "above-normal" => true,
                    other => return Err(format!("{a} is normal or above-normal, got {other:?}")),
                }
            }
            "--run-offset" => run_offset = value(a)?.parse::<usize>().map_err(|_| format!("{a} needs a whole number"))?,
            "--merge" => merge = value(a)?.split(',').map(|s| PathBuf::from(s.trim())).filter(|p| !p.as_os_str().is_empty()).collect(),
            "--quick" => quick = true,
            "--selftest" => selftest = true,
            "--list" => list = true,
            other => return Err(format!("unknown option {other}\n\n{USAGE}")),
        }
    }
    Ok(Args {
        photos,
        kinds,
        runs: runs.unwrap_or(if quick { 2 } else { 5 }),
        items: items.unwrap_or(if quick { 100 } else { 1000 }),
        baseline_secs: baseline.unwrap_or(if quick { 8 } else { 20 }),
        build_cmd,
        red_cmd,
        out,
        selftest,
        list,
        priority,
        frame_above_normal,
        normal_workers,
        run_offset,
        merge,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> Result<Args, String> {
        parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn the_defaults_are_five_runs_of_a_thousand() {
        let a = p(&[]).unwrap();
        assert_eq!((a.runs, a.items, a.baseline_secs), (5, 1000, 20));
        assert!(a.kinds.is_empty() && a.build_cmd.is_none() && a.photos.is_none() && !a.selftest && !a.list);
        assert_eq!(a.out, std::env::temp_dir().join("storylight-costharness"));
    }

    #[test]
    fn options_are_read() {
        let a = p(&["--photos", r"E:\Photography\x", "--kinds", "thumb,exif", "--runs", "3", "--items", "50", "--build-cmd", "do it", "--out", "o", "--baseline-secs", "4"]).unwrap();
        assert_eq!(a.photos, Some(PathBuf::from(r"E:\Photography\x")));
        assert_eq!(a.kinds, vec!["thumb".to_string(), "exif".to_string()]);
        assert_eq!((a.runs, a.items, a.baseline_secs), (3, 50, 4));
        assert_eq!(a.build_cmd.as_deref(), Some("do it"));
        assert_eq!(a.out, PathBuf::from("o"));
    }

    #[test]
    fn quick_makes_it_small_and_explicit_options_still_win() {
        let a = p(&["--quick"]).unwrap();
        assert_eq!((a.runs, a.items, a.baseline_secs), (2, 100, 8));
        let a = p(&["--runs", "4", "--quick"]).unwrap();
        assert_eq!((a.runs, a.items), (4, 100));
        let a = p(&["--quick", "--items", "7"]).unwrap();
        assert_eq!((a.runs, a.items), (2, 7));
    }

    #[test]
    fn mistakes_are_refused_by_name() {
        assert!(p(&["--nope"]).unwrap_err().contains("--nope"));
        assert!(p(&["--runs"]).unwrap_err().contains("--runs"));
        assert!(p(&["--runs", "x"]).unwrap_err().contains("--runs"));
        assert!(p(&["--runs", "0"]).unwrap_err().contains("--runs"));
        assert!(p(&["--help"]).unwrap_err().contains("--build-cmd"));
    }

    #[test]
    fn the_frame_probes_run_at_normal_unless_told_otherwise() {
        assert!(!p(&[]).unwrap().frame_above_normal);
        assert!(!p(&["--frame-priority", "normal"]).unwrap().frame_above_normal);
        assert!(p(&["--frame-priority", "above-normal"]).unwrap().frame_above_normal);
        assert!(p(&["--frame-priority", "high"]).unwrap_err().contains("--frame-priority"));
        assert!(p(&["--frame-priority"]).unwrap_err().contains("--frame-priority"));
    }

    #[test]
    fn the_workers_run_at_the_chore_pools_lowest_priority_unless_told_otherwise() {
        assert_eq!(p(&[]).unwrap().priority, Priority::Lowest);
        assert_eq!(p(&["--priority", "lowest"]).unwrap().priority, Priority::Lowest);
        assert_eq!(p(&["--priority", "below-normal"]).unwrap().priority, Priority::BelowNormal);
        assert_eq!(p(&["--priority", "normal"]).unwrap().priority, Priority::Normal);
        assert!(p(&["--priority", "high"]).unwrap_err().contains("--priority"));
        assert!(p(&["--priority"]).unwrap_err().contains("--priority"));
    }

    #[test]
    fn some_workers_can_be_held_at_normal() {
        assert_eq!(p(&[]).unwrap().normal_workers, 0);
        assert_eq!(p(&["--normal-workers", "2"]).unwrap().normal_workers, 2);
        assert!(p(&["--normal-workers", "x"]).unwrap_err().contains("--normal-workers"));
    }

    #[test]
    fn a_chunk_can_start_its_runs_at_an_offset_and_results_can_be_merged() {
        let a = p(&[]).unwrap();
        assert_eq!(a.run_offset, 0);
        assert!(a.merge.is_empty());
        let a = p(&["--run-offset", "3", "--runs", "2", "--merge", r"E:\a, E:\b"]).unwrap();
        assert_eq!((a.run_offset, a.runs), (3, 2));
        assert_eq!(a.merge, vec![PathBuf::from(r"E:\a"), PathBuf::from(r"E:\b")]);
        assert!(p(&["--run-offset", "x"]).unwrap_err().contains("--run-offset"));
        assert!(p(&["--run-offset"]).unwrap_err().contains("--run-offset"));
    }

    #[test]
    fn a_red_load_is_a_command_or_a_number_of_burners() {
        assert!(p(&[]).unwrap().red_cmd.is_none());
        assert_eq!(p(&["--red-cmd", "x"]).unwrap().red_cmd.as_deref(), Some("x"));
        assert!(p(&["--red-burners", "12"]).unwrap().red_cmd.unwrap().ends_with("--burn 12 600"));
        assert!(p(&["--red-burners", "0"]).unwrap_err().contains("--red-burners"));
    }

    #[test]
    fn the_flags_without_a_value() {
        let a = p(&["--selftest", "--list"]).unwrap();
        assert!(a.selftest && a.list);
    }
}

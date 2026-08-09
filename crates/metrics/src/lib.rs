//! System-health metrics — a sensing layer, not a scheduler.
//!
//! This crate answers one question: *how much headroom does the machine have
//! right now?* It reads CPU, memory, disk, and (behind a seam) GPU, and reduces
//! each to a **report-card grade** on a 0–4 scale:
//!
//! | grade | letter | colour | meaning                          |
//! |-------|--------|--------|----------------------------------|
//! | 4     | A      | green  | plenty of headroom               |
//! | 3     | B      | green  | comfortable                      |
//! | 2     | C      | yellow | getting tight — throttle         |
//! | 1     | D      | orange | nearly out — stop taking on work |
//! | 0     | F      | red    | shed load                        |
//!
//! (JW's aggregation pattern: raw reading + a small comparable grade. 4 is
//! rarely reached and the discrimination that matters is all at the bottom.)
//!
//! ## What this crate deliberately does NOT do
//!
//! It does not schedule, throttle, or actuate anything. It produces graded
//! readings; the *decision* of what to do with a grade — pause a chore, shrink
//! the index pool, adjust a concurrency cap — belongs to the scheduler
//! (`docs/design/task-system.md` §7), which is a separate, later piece of work.
//! In particular this crate does **not** commit a `min`-of-grades aggregation as
//! *the* dispatch-gate contract: [`Health::gate_min`] is offered as a
//! whole-machine "is the machine red?" status readout, and the scheduler is
//! free to gate a given resource on that resource's own grade instead. The
//! adversarial design review was explicit that baking a global-min gate or an
//! AIMD controller in here would be premature; both wait for the scheduler pass.
//!
//! ## Unknown is not a number
//!
//! A subsystem that can't be read (no GPU probe on this OS, a driver call that
//! failed) reports [`Grade::Unknown`], **not** a middling grade. Unknown is
//! excluded from aggregation entirely (see [`worst`]): treating "I don't know"
//! as a middling 2 would either throttle forever on a machine that can't read
//! its GPU, or — if treated as a good grade — mask a real red. So the min is
//! taken only over subsystems that actually reported.

use serde::Serialize;

pub mod gpu;
pub use gpu::{GpuProbe, GpuReading};

/// A report-card grade, 0 (F / red) .. 4 (A / green), or `Unknown` for a
/// subsystem that could not be read. Ordering is F < D < C < B < A; `Unknown`
/// is intentionally **not** ordered against the others — never compare or
/// `min` it directly, use [`worst`], which excludes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Grade {
    F,
    D,
    C,
    B,
    A,
    Unknown,
}

impl Grade {
    /// The numeric grade 0..=4, or `None` for [`Grade::Unknown`].
    pub fn score(self) -> Option<u8> {
        match self {
            Grade::F => Some(0),
            Grade::D => Some(1),
            Grade::C => Some(2),
            Grade::B => Some(3),
            Grade::A => Some(4),
            Grade::Unknown => None,
        }
    }

    /// Build a grade from a 0..=4 score; anything above 4 clamps to A.
    pub fn from_score(s: u8) -> Grade {
        match s {
            0 => Grade::F,
            1 => Grade::D,
            2 => Grade::C,
            3 => Grade::B,
            _ => Grade::A,
        }
    }

    /// The traffic-light band, for a status badge.
    pub fn band(self) -> Band {
        match self {
            Grade::F => Band::Red,
            Grade::D => Band::Orange,
            Grade::C => Band::Yellow,
            Grade::A | Grade::B => Band::Green,
            Grade::Unknown => Band::Unknown,
        }
    }
}

/// The four traffic-light states a grade maps onto (principle 2's vocabulary:
/// *don't make the machine red; avoid making it orange*).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Band {
    Green,
    Yellow,
    Orange,
    Red,
    Unknown,
}

/// The worst (lowest) grade of a set, **excluding** `Unknown`. Returns
/// `Unknown` only when every input is `Unknown` (nothing could be read). This
/// is the weakest-link aggregation the frame-quality score also uses, and the
/// reason a subsystem we can't read never drags the machine's grade down.
pub fn worst(grades: impl IntoIterator<Item = Grade>) -> Grade {
    grades
        .into_iter()
        .filter_map(|g| g.score().map(|s| (s, g)))
        .min_by_key(|(s, _)| *s)
        .map(|(_, g)| g)
        .unwrap_or(Grade::Unknown)
}

/// One subsystem's reading: the raw numbers behind the grade, plus the grade.
/// `raw` is kept so the grade thresholds can be recalibrated against real
/// machines without changing callers — exactly as the sharpness metric keeps
/// its raw variance-of-Laplacian.
#[derive(Clone, Debug, Serialize)]
pub struct Metric {
    /// What this measures: "processor", "memory", "storage", "gpu".
    pub kind: &'static str,
    pub grade: Grade,
    /// Human one-liner for a tooltip / log line.
    pub detail: String,
}

/// A full machine-health snapshot: one [`Metric`] per subsystem.
#[derive(Clone, Debug, Serialize)]
pub struct Health {
    pub processor: Metric,
    pub memory: Metric,
    pub storage: Metric,
    pub gpu: Metric,
}

impl Health {
    /// Every metric, for iteration.
    pub fn metrics(&self) -> [&Metric; 4] {
        [&self.processor, &self.memory, &self.storage, &self.gpu]
    }

    /// Whole-machine "is the machine red?" grade: the worst subsystem, unknowns
    /// excluded. **This is a status-badge readout, not a dispatch-gate rule** —
    /// see the crate docs. A scheduler that wants to run a catalog write should
    /// consult the resource that write actually uses, not this global min.
    pub fn gate_min(&self) -> Grade {
        worst(self.metrics().iter().map(|m| m.grade))
    }
}

// ------------------------------------------------------------ grading

// NOTE: these thresholds are PLACEHOLDERS. Unlike the sharpness thresholds
// (fitted to hand-labelled frames), nothing has been calibrated against a real
// machine under real Storylight load yet. The `examples/health_check` harness
// prints raw readings beside grades so they can be tuned; treat the bands below
// as a starting point, not a validated metric. Recalibrate before the scheduler
// relies on them.

/// Grade CPU load: `busy` is the average across cores, 0.0..=100.0.
fn grade_processor(busy: f32) -> Grade {
    Grade::from_score(if busy < 25.0 {
        4
    } else if busy < 50.0 {
        3
    } else if busy < 70.0 {
        2
    } else if busy < 85.0 {
        1
    } else {
        0
    })
}

/// Grade memory by the fraction still available, 0.0..=1.0.
fn grade_memory(avail_frac: f32) -> Grade {
    Grade::from_score(if avail_frac > 0.50 {
        4
    } else if avail_frac > 0.30 {
        3
    } else if avail_frac > 0.15 {
        2
    } else if avail_frac > 0.08 {
        1
    } else {
        0
    })
}

/// Grade storage by free-space fraction of the working disk, 0.0..=1.0. A
/// coarse proxy: free space, not I/O saturation, which sysinfo can't give us
/// cheaply. Enough to stop warming a thumbnail cache onto a near-full disk.
fn grade_storage(free_frac: f32) -> Grade {
    Grade::from_score(if free_frac > 0.20 {
        4
    } else if free_frac > 0.10 {
        3
    } else if free_frac > 0.05 {
        2
    } else if free_frac > 0.02 {
        1
    } else {
        0
    })
}

// ------------------------------------------------------------ sampling

/// Owns the OS handles and samples them on a cadence. Construct once (it holds
/// a `sysinfo::System` so CPU deltas are meaningful between samples) and call
/// [`Monitor::sample`] every 1–2 s from the monitor service; the dispatch path
/// reads the last [`Health`] cheaply and never triggers a fresh sample itself.
pub struct Monitor {
    sys: sysinfo::System,
    disks: sysinfo::Disks,
    probe: Box<dyn GpuProbe>,
    /// The disk we care about (where the catalog + caches live); the disk whose
    /// mount point is the longest prefix of this path is graded.
    working_path: std::path::PathBuf,
}

impl Monitor {
    /// A monitor watching the given working directory's disk (pass the catalog
    /// / cache root), with the platform's default GPU probe.
    pub fn new(working_path: impl Into<std::path::PathBuf>) -> Self {
        Monitor {
            sys: sysinfo::System::new(),
            disks: sysinfo::Disks::new_with_refreshed_list(),
            probe: gpu::default_probe(),
            working_path: working_path.into(),
        }
    }

    /// Swap in a different GPU probe (tests, or a fitted vendor probe later).
    pub fn with_probe(mut self, probe: Box<dyn GpuProbe>) -> Self {
        self.probe = probe;
        self
    }

    /// Refresh the OS handles and produce a graded snapshot. CPU usage is a
    /// delta since the previous refresh, so the first sample right after
    /// construction reads ~0 busy; call once to prime, then on the cadence.
    pub fn sample(&mut self) -> Health {
        self.sys.refresh_memory();
        self.sys.refresh_cpu_usage();

        let cpus = self.sys.cpus();
        let busy = if cpus.is_empty() {
            0.0
        } else {
            cpus.iter().map(|c| c.cpu_usage()).sum::<f32>() / cpus.len() as f32
        };
        let processor = Metric {
            kind: "processor",
            grade: grade_processor(busy),
            detail: format!("{busy:.0}% busy across {} cores", cpus.len()),
        };

        let total = self.sys.total_memory();
        let avail = self.sys.available_memory();
        let avail_frac = if total > 0 {
            avail as f32 / total as f32
        } else {
            0.0
        };
        let memory = Metric {
            kind: "memory",
            grade: if total > 0 {
                grade_memory(avail_frac)
            } else {
                Grade::Unknown
            },
            detail: format!(
                "{} / {} GiB free ({:.0}%)",
                avail / (1 << 30),
                total / (1 << 30),
                avail_frac * 100.0
            ),
        };

        self.disks.refresh(false);
        let storage = self.grade_working_disk();

        let gpu = match self.probe.read() {
            Some(r) => Metric {
                kind: "gpu",
                grade: r.grade(),
                detail: r.describe(),
            },
            None => Metric {
                kind: "gpu",
                grade: Grade::Unknown,
                detail: "no GPU probe on this platform".into(),
            },
        };

        Health {
            processor,
            memory,
            storage,
            gpu,
        }
    }

    /// Find the disk whose mount point is the longest prefix of `working_path`
    /// and grade it by free-space fraction. Unknown if no disk matches.
    fn grade_working_disk(&self) -> Metric {
        let best = self
            .disks
            .list()
            .iter()
            .filter(|d| self.working_path.starts_with(d.mount_point()))
            .max_by_key(|d| d.mount_point().as_os_str().len());

        match best {
            Some(d) if d.total_space() > 0 => {
                let free_frac = d.available_space() as f32 / d.total_space() as f32;
                Metric {
                    kind: "storage",
                    grade: grade_storage(free_frac),
                    detail: format!(
                        "{} / {} GiB free on {} ({:.0}%)",
                        d.available_space() / (1 << 30),
                        d.total_space() / (1 << 30),
                        d.mount_point().display(),
                        free_frac * 100.0
                    ),
                }
            }
            _ => Metric {
                kind: "storage",
                grade: Grade::Unknown,
                detail: format!("no disk found for {}", self.working_path.display()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grade_scores_round_trip() {
        for s in 0u8..=4 {
            assert_eq!(Grade::from_score(s).score(), Some(s));
        }
        assert_eq!(Grade::from_score(9).score(), Some(4));
        assert_eq!(Grade::Unknown.score(), None);
    }

    #[test]
    fn worst_excludes_unknown() {
        // Unknown never drags the result down while something real reported.
        assert_eq!(worst([Grade::A, Grade::Unknown]), Grade::A);
        assert_eq!(worst([Grade::B, Grade::F, Grade::Unknown]), Grade::F);
        // All-unknown is the only way to get Unknown out.
        assert_eq!(worst([Grade::Unknown, Grade::Unknown]), Grade::Unknown);
        assert_eq!(worst([]), Grade::Unknown);
    }

    #[test]
    fn bands_follow_principle_two() {
        assert_eq!(Grade::A.band(), Band::Green);
        assert_eq!(Grade::B.band(), Band::Green);
        assert_eq!(Grade::C.band(), Band::Yellow);
        assert_eq!(Grade::D.band(), Band::Orange);
        assert_eq!(Grade::F.band(), Band::Red);
        assert_eq!(Grade::Unknown.band(), Band::Unknown);
    }

    #[test]
    fn threshold_boundaries() {
        assert_eq!(grade_processor(0.0), Grade::A);
        assert_eq!(grade_processor(90.0), Grade::F);
        assert_eq!(grade_memory(0.9), Grade::A);
        assert_eq!(grade_memory(0.05), Grade::F);
        assert_eq!(grade_storage(0.5), Grade::A);
        assert_eq!(grade_storage(0.01), Grade::F);
    }
}

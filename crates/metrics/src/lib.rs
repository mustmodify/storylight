//! System-health metrics — a sensing layer, not a scheduler.
//!
//! This crate answers one question: *how much headroom does the machine have
//! right now?* It reads CPU, memory, disk, and (behind a seam) GPU, and reduces
//! each to a **score** on a 0–4 scale (JW's convention: the *number* is a score
//! / points, like a GPA; the A–F *letter* is the grade you read off it):
//!
//! | score | grade | colour | meaning                          |
//! |-------|-------|--------|----------------------------------|
//! | 4     | A     | green  | plenty of headroom               |
//! | 3     | B     | green  | comfortable                      |
//! | 2     | C     | yellow | getting tight — throttle         |
//! | 1     | D     | orange | nearly out — stop taking on work |
//! | 0     | F     | red    | shed load                        |
//!
//! (JW's aggregation pattern: raw reading + a small comparable score. 4 is
//! rarely reached and the discrimination that matters is all at the bottom.)
//!
//! ## What this crate deliberately does NOT do
//!
//! It does not schedule, throttle, or actuate anything. It produces scored
//! readings; the *decision* of what to do with a score — pause a chore, shrink
//! the index pool, adjust a concurrency cap — belongs to the scheduler
//! (`docs/design/task-system.md` §7), which is a separate, later piece of work.
//! In particular this crate does **not** commit a `min`-of-scores aggregation as
//! *the* dispatch-gate contract: [`Health::gate_min`] is offered as a
//! whole-machine "is the machine red?" status readout, and the scheduler is
//! free to gate a given resource on that resource's own score instead. The
//! adversarial design review was explicit that baking a global-min gate or an
//! AIMD controller in here would be premature; both wait for the scheduler pass.
//!
//! ## Unknown is not a number
//!
//! A subsystem that can't be read (no GPU probe on this OS, a driver call that
//! failed) reports [`Score::Unknown`], **not** a middling score. Unknown is
//! excluded from aggregation entirely (see [`worst`]): treating "I don't know"
//! as a middling 2 would either throttle forever on a machine that can't read
//! its GPU, or — if treated as a good score — mask a real red. So the min is
//! taken only over subsystems that actually reported.

use serde::Serialize;

pub mod gpu;
pub use gpu::{GpuProbe, GpuReading};

/// A health **score**: a *decimal* on 0.0 (worst / F / red) .. 4.0 (best / A /
/// green), or `Unknown` for a subsystem that could not be read. It is a float
/// on purpose — scores are routinely computed continuously ("4.0 less 0.1 for
/// every N…"), so an integer would throw the fractions away. The number is the
/// score; the A–F letter ([`Score::grade`]) and the colour ([`Score::band`]) are
/// read off it by rounding. Never compare or `min` `Unknown` directly — use
/// [`worst`], which excludes it. (No `Eq`/`Hash`: it wraps an `f32`.)
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Score {
    /// Points, a decimal clamped to 0.0..=4.0.
    Points(f32),
    Unknown,
}

impl Score {
    /// The numeric score 0.0..=4.0, or `None` for [`Score::Unknown`].
    pub fn points(self) -> Option<f32> {
        match self {
            Score::Points(p) => Some(p),
            Score::Unknown => None,
        }
    }

    /// Build a score from a point value, clamped to 0.0..=4.0.
    pub fn from_points(p: f32) -> Score {
        Score::Points(p.clamp(0.0, 4.0))
    }

    /// The A–F letter grade this score reads as (rounded to the nearest whole
    /// point), or `None` if unknown.
    pub fn grade(self) -> Option<char> {
        self.points()
            .map(|p| ['F', 'D', 'C', 'B', 'A'][p.round().clamp(0.0, 4.0) as usize])
    }

    /// The traffic-light band, for a status badge. Boundaries at the half-point
    /// so they line up with the rounded letter grade.
    pub fn band(self) -> Band {
        match self.points() {
            None => Band::Unknown,
            Some(p) if p < 0.5 => Band::Red,
            Some(p) if p < 1.5 => Band::Orange,
            Some(p) if p < 2.5 => Band::Yellow,
            Some(_) => Band::Green,
        }
    }
}

/// The four traffic-light states a score maps onto (principle 2's vocabulary:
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

/// The worst (lowest) score of a set, **excluding** `Unknown`. Returns
/// `Unknown` only when every input is `Unknown` (nothing could be read). This
/// is the weakest-link aggregation the frame-quality score also uses, and the
/// reason a subsystem we can't read never drags the machine's score down.
pub fn worst(scores: impl IntoIterator<Item = Score>) -> Score {
    scores
        .into_iter()
        .filter_map(|s| s.points())
        .reduce(f32::min)
        .map(Score::Points)
        .unwrap_or(Score::Unknown)
}

/// One subsystem's reading: the raw numbers behind the score, plus the score.
/// `raw` is kept so the score thresholds can be recalibrated against real
/// machines without changing callers — exactly as the sharpness metric keeps
/// its raw variance-of-Laplacian.
#[derive(Clone, Debug, Serialize)]
pub struct Metric {
    /// What this measures: "processor", "memory", "storage", "gpu".
    pub kind: &'static str,
    pub score: Score,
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

    /// Whole-machine "is the machine red?" score: the worst subsystem, unknowns
    /// excluded. **This is a status-badge readout, not a dispatch-gate rule** —
    /// see the crate docs. A scheduler that wants to run a catalog write should
    /// consult the resource that write actually uses, not this global min.
    pub fn gate_min(&self) -> Score {
        worst(self.metrics().iter().map(|m| m.score))
    }
}

// ------------------------------------------------------------ scoring

// NOTE: these thresholds are a SANITY-CHECKED BASELINE, not yet a fitted metric.
// Unlike the sharpness thresholds (fitted to hand-labelled frames), these were
// only eyeballed against one real machine (2026-08-16, 12-core / 15 GiB): at
// idle it reads green (CPU A, memory/storage B), and under synthetic CPU
// saturation (~88% busy) the processor score steps cleanly to 0/F/red — so the
// bands transition sanely and the dispatch gate (`tasks::gate`) reads red when
// the CPU is pegged, which is what it should do. What is STILL not done:
//   - calibration under real Storylight load (a live scan/import), not a
//     synthetic CPU burn — the numbers below have never seen the actual
//     fingerprint/thumbnail workload the gate exists to police;
//   - memory and storage bands were reasoned about, not driven to their edges
//     (pushing a machine to low RAM / full disk to observe them is unsafe here);
//   - GPU now reads on Windows (the DXGI VRAM-budget probe, #48 — verified on an
//     RTX 2060), but its VRAM bands are placeholders like the rest, and util/
//     temperature are still absent. Non-Windows still reads Unknown.
// The `examples/health_check` harness prints raw readings beside scores (run it
// during a real scan). Treat the bands below as a validated-shape starting
// point; refit the numbers before leaning hard on them.

/// Score CPU load: `busy` is the average across cores, 0.0..=100.0.
fn score_processor(busy: f32) -> Score {
    Score::from_points(if busy < 25.0 {
        4.0
    } else if busy < 50.0 {
        3.0
    } else if busy < 70.0 {
        2.0
    } else if busy < 85.0 {
        1.0
    } else {
        0.0
    })
}

/// Score memory by the fraction still available, 0.0..=1.0.
fn score_memory(avail_frac: f32) -> Score {
    Score::from_points(if avail_frac > 0.50 {
        4.0
    } else if avail_frac > 0.30 {
        3.0
    } else if avail_frac > 0.15 {
        2.0
    } else if avail_frac > 0.08 {
        1.0
    } else {
        0.0
    })
}

/// Score storage by free-space fraction of the working disk, 0.0..=1.0. A
/// coarse proxy: free space, not I/O saturation, which sysinfo can't give us
/// cheaply. Enough to stop warming a thumbnail cache onto a near-full disk.
fn score_storage(free_frac: f32) -> Score {
    Score::from_points(if free_frac > 0.20 {
        4.0
    } else if free_frac > 0.10 {
        3.0
    } else if free_frac > 0.05 {
        2.0
    } else if free_frac > 0.02 {
        1.0
    } else {
        0.0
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
    /// mount point is the longest prefix of this path is scored.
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

    /// Refresh the OS handles and produce a scored snapshot. CPU usage is a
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
            score: score_processor(busy),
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
            score: if total > 0 {
                score_memory(avail_frac)
            } else {
                Score::Unknown
            },
            detail: format!(
                "{} / {} GiB free ({:.0}%)",
                avail / (1 << 30),
                total / (1 << 30),
                avail_frac * 100.0
            ),
        };

        self.disks.refresh(false);
        let storage = self.score_working_disk();

        let gpu = match self.probe.read() {
            Some(r) => Metric {
                kind: "gpu",
                score: r.score(),
                detail: r.describe(),
            },
            None => Metric {
                kind: "gpu",
                score: Score::Unknown,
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
    /// and score it by free-space fraction. Unknown if no disk matches.
    fn score_working_disk(&self) -> Metric {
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
                    score: score_storage(free_frac),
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
                score: Score::Unknown,
                detail: format!("no disk found for {}", self.working_path.display()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_round_trip_and_clamp() {
        for p in [0.0, 1.0, 2.5, 3.7, 4.0] {
            assert_eq!(Score::from_points(p).points(), Some(p));
        }
        assert_eq!(Score::from_points(9.0).points(), Some(4.0));
        assert_eq!(Score::from_points(-1.0).points(), Some(0.0));
        assert_eq!(Score::Unknown.points(), None);
    }

    #[test]
    fn grade_letters_read_off_the_score() {
        assert_eq!(Score::from_points(0.0).grade(), Some('F'));
        assert_eq!(Score::from_points(1.0).grade(), Some('D'));
        assert_eq!(Score::from_points(2.0).grade(), Some('C'));
        assert_eq!(Score::from_points(3.0).grade(), Some('B'));
        assert_eq!(Score::from_points(4.0).grade(), Some('A'));
        // A decimal rounds to its nearest letter: 3.7 reads as an A, 3.4 a B.
        assert_eq!(Score::from_points(3.7).grade(), Some('A'));
        assert_eq!(Score::from_points(3.4).grade(), Some('B'));
        assert_eq!(Score::Unknown.grade(), None);
    }

    #[test]
    fn worst_is_a_decimal_min_excluding_unknown() {
        // Unknown never drags the result down while something real reported.
        assert_eq!(worst([Score::from_points(4.0), Score::Unknown]), Score::Points(4.0));
        // A genuine fractional min survives — not rounded away.
        assert_eq!(
            worst([Score::from_points(3.5), Score::from_points(2.3), Score::Unknown]),
            Score::Points(2.3)
        );
        // All-unknown is the only way to get Unknown out.
        assert_eq!(worst([Score::Unknown, Score::Unknown]), Score::Unknown);
        assert_eq!(worst([]), Score::Unknown);
    }

    #[test]
    fn bands_follow_principle_two() {
        assert_eq!(Score::from_points(4.0).band(), Band::Green);
        assert_eq!(Score::from_points(2.5).band(), Band::Green);
        assert_eq!(Score::from_points(2.0).band(), Band::Yellow);
        assert_eq!(Score::from_points(1.0).band(), Band::Orange);
        assert_eq!(Score::from_points(0.4).band(), Band::Red);
        assert_eq!(Score::Unknown.band(), Band::Unknown);
    }

    #[test]
    fn threshold_boundaries() {
        assert_eq!(score_processor(0.0), Score::Points(4.0));
        assert_eq!(score_processor(90.0), Score::Points(0.0));
        assert_eq!(score_memory(0.9), Score::Points(4.0));
        assert_eq!(score_memory(0.05), Score::Points(0.0));
        assert_eq!(score_storage(0.5), Score::Points(4.0));
        assert_eq!(score_storage(0.01), Score::Points(0.0));
    }
}

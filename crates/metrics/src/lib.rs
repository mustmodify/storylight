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
//! (`docs/design/task-system.md` §7): today `app/src-tauri/src/tasks.rs` (the
//! per-resource throttle on a chore) and `work.rs` (the per-photo queue's red limit).
//! In particular this crate does **not** commit a `min`-of-scores aggregation as
//! *the* throttling contract: [`Health::low_score`] is offered as a
//! whole-machine "is the machine red?" status readout, and the scheduler is
//! free to throttle a given resource on that resource's own score instead. The
//! adversarial design review was explicit that baking a global-min throttle or an
//! AIMD controller in here would be premature; the throttle that exists reads the
//! scores it chooses, and an AIMD controller is not built.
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

pub mod top;
pub mod budget;
pub mod drive;
pub mod gpu;
pub mod load;
pub mod place;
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

    /// The A–F letter grade this score reads as, or `None` if unknown: the
    /// app's one letter rule, `storylight_grade::letter` (A from 3.5, B from
    /// 2.5, C from 1.5, D from 0.7, else F), the same the photo rubrics use.
    pub fn grade(self) -> Option<char> {
        self.points().map(storylight_grade::letter)
    }

    /// The colour band, for a status badge — the five states of the README score
    /// table, one colour per letter ([`Score::grade`]): A→teal, B→green,
    /// C→yellow, D→orange, F→red.
    pub fn band(self) -> Band {
        match self.grade() {
            None => Band::Unknown,
            Some('A') => Band::Teal,
            Some('B') => Band::Green,
            Some('C') => Band::Yellow,
            Some('D') => Band::Orange,
            Some(_) => Band::Red,
        }
    }
}

/// The five colour states a score maps onto — the README score table's bands
/// (principle 2's vocabulary: *don't make the machine red; avoid making it
/// orange*). Teal is the A range (≥ 3.5); red is a failure (< 0.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Band {
    Teal,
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
    /// What this measures: "processor", "memory", "disk_free" (free space on the working disk), "vram_pressure" (this process's share of its video-memory budget).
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
    /// Free space on the working disk (renamed from `storage`, #975: it was never a load reading; see [`load`] for those).
    pub disk_free: Metric,
    /// This process's share of its video-memory budget (renamed from `gpu`, #975: not the GPU's load; see [`load`]).
    pub vram_pressure: Metric,
    /// Bytes of memory the OS reports as available at this sample, the number
    /// behind `memory`'s score (0 when it could not be read).
    pub available_memory: u64,
    /// The processor's busy share split into Storylight's own and the rest (#1008).
    pub cpu: CpuShares,
}

/// The whole machine's processor busy percent, Storylight's own share of it, and whether the background holds read the machine
/// less that share (#1008, JW 291a). `Default` is "no split": the holds read the whole machine, as before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct CpuShares {
    pub busy: f32,
    /// Storylight's own exe's share of the machine, percent. The holds subtract this and nothing else (Tech Lead's ruling, #1008).
    pub own: f32,
    /// The share of the exe's WebView2 descendants (the page), found through the process tree. Shown as Storylight's, but the holds do not subtract it:
    /// page load still makes background work wait.
    pub own_page: f32,
    pub holds_read_others: bool,
}

impl CpuShares {
    /// What the holds read: the machine's busy percent less the exe's share only, 0..=100.
    pub fn others(&self) -> f32 {
        (self.busy - self.own).clamp(0.0, 100.0)
    }
    /// What JW sees as Storylight's: the exe plus the page.
    pub fn storylight(&self) -> f32 {
        self.own + self.own_page
    }
    /// What JW sees as other programs': the machine less all of Storylight.
    pub fn others_shown(&self) -> f32 {
        (self.busy - self.storylight()).clamp(0.0, 100.0)
    }
}

impl Health {
    /// Every metric, for iteration.
    pub fn metrics(&self) -> [&Metric; 4] {
        [&self.processor, &self.memory, &self.disk_free, &self.vram_pressure]
    }

    /// Whole-machine "is the machine red?" score: the worst subsystem, unknowns
    /// excluded. **This is a status-badge readout, not a throttling rule** —
    /// see the crate docs. A scheduler that wants to run a catalog write should
    /// consult the resource that write actually uses, not this global min.
    pub fn low_score(&self) -> Score {
        worst(self.metrics().iter().map(|m| m.score))
    }

    /// The processor score the background holds read (#1008): the machine less Storylight's own share when `cpu.holds_read_others`, else
    /// [`Health::processor`]'s own score. The pill and `low_score` keep the whole machine.
    pub fn holds_processor_score(&self) -> Score {
        if self.cpu.holds_read_others { score_processor(self.cpu.others()) } else { self.processor.score }
    }

    /// The one plain line for "this is waiting on the machine, not the app being slow" (#535), worded from the worst reading that
    /// is orange or red (a D or an F, where the throttle slows or stops chores), or `None` when the machine is healthy. ONE helper,
    /// so every place that waits on the health gate says it the same way. The numbers are this sample's own.
    pub fn wait_line(&self) -> Option<String> {
        self.wait_cause().map(|c| format!("Waiting: {c}."))
    }

    /// The cause alone ("the computer is busy (processor at 95%)"), for text that says it in its own sentence (the MCP tools);
    /// the same reading as [`Health::wait_line`].
    pub fn wait_cause(&self) -> Option<String> {
        let (kind, score) = [(self.processor.kind, self.holds_processor_score()), (self.memory.kind, self.memory.score), (self.vram_pressure.kind, self.vram_pressure.score), (self.disk_free.kind, self.disk_free.score)]
            .into_iter()
            .filter(|(_, s)| matches!(s.band(), Band::Orange | Band::Red))
            .filter_map(|(k, s)| s.points().map(|p| (k, p)))
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        Some(match kind {
            // The processor score is a straight ramp from 10% busy (4.0) to 90% (0.0): read the percentage back off it.
            "processor" if self.cpu.holds_read_others => format!(
                "the computer is busy (other programs are using {:.0}% of the processor, Storylight {:.0}%)",
                self.cpu.others_shown(),
                self.cpu.storylight()
            ),
            "processor" => format!("the computer is busy (processor at {:.0}%)", 10.0 + 80.0 * (1.0 - score / 4.0)),
            "memory" => format!("memory is low ({} GB free)", gib(self.available_memory)),
            "vram_pressure" => "graphics memory is nearly full".to_string(),
            _ => "the disk is nearly full".to_string(),
        })
    }
}

// ------------------------------------------------------------ scoring

// The scores are CONTINUOUS, not stepped: 4.0 is *optimal* — the score a healthy
// machine at light load should actually read — and it decays smoothly toward 0
// as a resource comes under real pressure (design §7: "a decimal … 4.0 less 0.1
// for every …"). An earlier stepped version topped out low (a normal 45%-free
// machine capped at 3.0, and `min` pinned the whole machine there), which read as
// "why isn't it 4?"; these curves fix that and give the in-between values (3.6,
// 2.8, …) the decimal score was always meant to carry.
//
// The knee points are still a first calibration against one machine (12-core /
// 15 GiB / RTX 2060), not fitted to real Storylight load — but the *shape* now
// matches the intent, and the throttle still reads red under genuine saturation
// (~88% CPU → ~0.1). `examples/health_check` prints raw readings beside scores;
// refit the knees before leaning hard on them (#47).

/// Map `x` from `lo`..`hi` onto 0.0..1.0, clamped (lo→0, hi→1). The building
/// block for the continuous scores.
pub(crate) fn ramp(x: f32, lo: f32, hi: f32) -> f32 {
    ((x - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// Score CPU load: 4.0 up to light load (~10% busy), decaying to 0 as the cores
/// saturate (~90%). `busy` is the average across cores, 0.0..=100.0.
fn score_processor(busy: f32) -> Score {
    Score::from_points(4.0 * (1.0 - ramp(busy, 10.0, 90.0)))
}

/// The band the processor score alone gives for `busy` (average across cores, 0..=100): red from about 76% busy. Public so the cost
/// harness (#1002) can refuse to call a load "red" when the machine did not reach it; it is the same function the health score uses.
pub fn processor_band(busy: f32) -> Band {
    score_processor(busy).band()
}

/// Score memory the same way [`score_storage`] scores the disk: the **better**
/// of a free-*fraction* ramp and an absolute free-**GiB** ramp (#47d).
///
/// The fraction alone was over-alarmist. JW's machine reading 3 GiB free / 24%
/// scored a C, and 3 GiB of real headroom is not a C — nothing Storylight does
/// needs more than a fraction of that at once, and the throttle holds back chores on
/// the strength of this number, so an over-harsh score makes the app slower for
/// no reason. Taking the max means a roomy machine at a low percentage reads
/// healthy while a machine genuinely down to its last gigabyte still reads low,
/// because then *both* terms are low.
///
/// **Not** folding in absolute RAM to push a *small* machine's score down (the
/// old #47b): JW reversed that on 2026-08-23 — "drop 47b if it improves grades,
/// I was wrong". The two pulled in opposite directions, and the reason 47b is
/// the one that goes: the score exists to decide whether to run a chore right
/// now, and "this computer has 8 GB" is not a reason to refuse — it is a fact
/// about the machine, not about pressure on it. A small machine under no
/// pressure should read healthy and get on with the work.
///
/// `avail_frac` is 0.0..=1.0; `avail_gib` is absolute available memory.
fn score_memory(avail_frac: f32, avail_gib: f32) -> Score {
    let by_frac = 4.0 * ramp(avail_frac, 0.05, 0.40);
    // Knees chosen against what Storylight actually needs at once: a Bayer plane
    // is ~93 MB and the decode store takes 40% of what is available, so a couple
    // of gigabytes is genuine headroom, not a warning. 3 GiB free reads as a B.
    let by_abs = 4.0 * ramp(avail_gib, 0.5, 4.0);
    Score::from_points(by_frac.max(by_abs))
}

/// Score the working disk: 4.0 with ample room, decaying only under real
/// pressure. Takes the **better** of a free-fraction ramp and an absolute-GiB
/// ramp, so a large drive with hundreds of GiB free reads healthy even at a low
/// percentage (a 4 TB disk at 12% is 480 GiB — not a problem), while a small
/// drive is still judged by its fraction. A coarse proxy: free space, not I/O
/// saturation, which sysinfo can't give us cheaply.
fn score_storage(free_frac: f32, free_gib: f32) -> Score {
    let by_frac = 4.0 * ramp(free_frac, 0.03, 0.15);
    let by_abs = 4.0 * ramp(free_gib, 10.0, 100.0);
    Score::from_points(by_frac.max(by_abs))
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
    /// Disk and GPU busy readings (#975), read by [`Monitor::read_load`] on the caller's thread; logged, not scored.
    load: Box<dyn load::LoadProbe>,
    /// The disk we care about (where the catalog + caches live); the disk whose
    /// mount point is the longest prefix of this path is scored.
    working_path: std::path::PathBuf,
    /// The last sample's whole-machine CPU busy percent, and this program's own share of the machine (percent), for [`Monitor::cpu_shares`].
    last_busy: f32,
    last_own: f32,
    /// (when, this program's CPU time in 100 ns units) at the last sample, for the own share (Windows).
    #[cfg(windows)]
    own_prev: Option<(std::time::Instant, u64)>,
    /// The page's processes (descendants of this one, by parent pid), re-found every [`PAGE_TREE_EVERY`]; the last sample's share of them.
    last_page: f32,
    #[cfg(windows)]
    page: PageProbe,
}

/// How often the process tree is walked to find the page's processes: the snapshot costs more than reading times, and the set changes rarely.
const PAGE_TREE_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// Every process under `root` (children, their children, ...) from (pid, parent pid) pairs, by the tree and never by name. `root` itself is not listed.
/// A parent pid can be reused after its owner exits; a walk from our own live pid is safe from that for its children and a stale pair only adds a process.
pub(crate) fn descendants(root: u32, pairs: &[(u32, u32)]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for &(pid, ppid) in pairs {
            if ppid == parent && pid != root && !out.contains(&pid) {
                out.push(pid);
                frontier.push(pid);
            }
        }
    }
    out
}

/// The page's CPU time per process, refreshed per sample; the tree only every [`PAGE_TREE_EVERY`] (Windows).
#[cfg(windows)]
#[derive(Default)]
struct PageProbe {
    pids: Vec<u32>,
    walked: Option<std::time::Instant>,
    prev: Option<(std::time::Instant, std::collections::HashMap<u32, u64>)>,
}

/// (pid, parent pid) of every process (Windows Toolhelp snapshot).
#[cfg(windows)]
fn process_pairs() -> Option<Vec<(u32, u32)>> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    // SAFETY: the snapshot handle is closed below; the entry is a live local with dwSize set as the API requires.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut out = Vec::new();
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                out.push((e.th32ProcessID, e.th32ParentProcessID));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        Some(out)
    }
}

/// One process's kernel plus user CPU time in 100 ns units, or `None` if it cannot be opened (it has gone, or is not ours to query).
#[cfg(windows)]
fn process_cpu_100ns(pid: u32) -> Option<u64> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: the handle is closed before returning; the FILETIMEs are live locals.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok();
        let _ = CloseHandle(h);
        let ft = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        ok.then(|| ft(k) + ft(u))
    }
}

/// This program's kernel plus user CPU time so far, in 100 ns units (Windows).
#[cfg(windows)]
fn own_cpu_100ns() -> Option<u64> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: GetCurrentProcess is a pseudo-handle that needs no closing; the four FILETIMEs are live locals.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u).ok()? };
    let ft = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    Some(ft(k) + ft(u))
}

/// Bytes as GiB to one decimal: whole numbers read "0 / 15 GiB free" on a nearly full disk.
fn gib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1u64 << 30) as f64)
}

/// `p` made absolute against the current directory (not resolved further): a relative path
/// never starts with a disk's mount point, so the working disk was never found.
fn absolute(p: std::path::PathBuf) -> std::path::PathBuf {
    std::path::absolute(&p).unwrap_or(p)
}

impl Monitor {
    /// A monitor watching the given working directory's disk (pass the catalog
    /// / cache root), with the platform's default GPU probe.
    pub fn new(working_path: impl Into<std::path::PathBuf>) -> Self {
        let working_path = absolute(working_path.into());
        Monitor {
            sys: sysinfo::System::new(),
            disks: sysinfo::Disks::new_with_refreshed_list(),
            probe: gpu::default_probe(),
            load: load::default_load_probe(),
            working_path,
            last_busy: 0.0,
            last_own: 0.0,
            #[cfg(windows)]
            own_prev: None,
            last_page: 0.0,
            #[cfg(windows)]
            page: PageProbe::default(),
        }
    }

    /// This program's share of the machine's processor, as the exe's and as the page's (its WebView2 descendants), in percent (#1008). The ONE place
    /// that says what counts as Storylight's own; the holds subtract the first only.
    fn own_shares(&mut self, n_cpus: usize) -> (f32, f32) {
        let exe = self.own_share(n_cpus);
        (exe, self.page_share(n_cpus))
    }

    /// The page's processes' share of the machine since the last call (Windows; 0 elsewhere). The tree is walked every [`PAGE_TREE_EVERY`] on this thread;
    /// each sample only reads the times of the pids already found.
    fn page_share(&mut self, n_cpus: usize) -> f32 {
        #[cfg(windows)]
        {
            let now = std::time::Instant::now();
            if self.page.walked.map_or(true, |t| now.duration_since(t) >= PAGE_TREE_EVERY) {
                if let Some(pairs) = process_pairs() {
                    self.page.pids = descendants(std::process::id(), &pairs);
                    self.page.walked = Some(now);
                }
            }
            let times: std::collections::HashMap<u32, u64> = self.page.pids.iter().filter_map(|&p| process_cpu_100ns(p).map(|c| (p, c))).collect();
            let share = match &self.page.prev {
                Some((t0, before)) if now > *t0 => {
                    let wall = now.duration_since(*t0).as_secs_f64();
                    let used: u64 = times.iter().map(|(p, c1)| before.get(p).map_or(0, |c0| c1.saturating_sub(*c0))).sum();
                    (used as f64 / 1e7 / (wall * n_cpus.max(1) as f64) * 100.0) as f32
                }
                _ => 0.0,
            };
            self.page.prev = Some((now, times));
            share.clamp(0.0, 100.0)
        }
        #[cfg(not(windows))]
        {
            let _ = n_cpus;
            0.0
        }
    }

    /// This program's share of the whole machine's CPU since the last call, in percent. Measured: sysinfo's per-process refresh costs 11 ms even for one
    /// process (it reads every process on Windows), too much for a 1.5 s sampler, so on Windows the program's own CPU time comes from
    /// GetProcessTimes, which takes microseconds. Elsewhere sysinfo's refresh of this one process is used.
    fn own_share(&mut self, n_cpus: usize) -> f32 {
        #[cfg(windows)]
        {
            let now = std::time::Instant::now();
            let cpu = own_cpu_100ns();
            let share = match (self.own_prev, cpu) {
                (Some((t0, c0)), Some(c1)) if now > t0 => {
                    let wall = now.duration_since(t0).as_secs_f64();
                    (c1.saturating_sub(c0) as f64 / 1e7 / (wall * n_cpus.max(1) as f64) * 100.0) as f32
                }
                _ => 0.0,
            };
            self.own_prev = cpu.map(|c| (now, c));
            share.clamp(0.0, 100.0)
        }
        #[cfg(not(windows))]
        {
            let Ok(pid) = sysinfo::get_current_pid() else { return 0.0 };
            self.sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
            self.sys.process(pid).map(|p| (p.cpu_usage() / n_cpus.max(1) as f32).clamp(0.0, 100.0)).unwrap_or(0.0)
        }
    }

    /// The last sample's whole-machine CPU busy percent and this program's own share of the machine (percent). Both 0 before a sample.
    pub fn cpu_shares(&self) -> (f32, f32) {
        (self.last_busy, self.last_own)
    }

    /// [`Monitor::read_load`] with each disk's numbers beside it (#980), from one collection.
    pub fn read_load_by_disk(&mut self) -> (load::LoadReading, Vec<load::DiskLoad>) {
        self.load.read_by_disk()
    }

    /// How busy the disk and the GPU are right now (#975): readings only, never scored and never part of [`Health`]. A counter that
    /// cannot be read is `None`. Call it from the monitor\'s own thread.
    pub fn read_load(&mut self) -> load::LoadReading {
        self.load.read()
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
        let n_cpus = cpus.len();
        let busy = if cpus.is_empty() {
            0.0
        } else {
            cpus.iter().map(|c| c.cpu_usage()).sum::<f32>() / n_cpus as f32
        };
        // This program's own share of the machine, so a caller can tell the machine's load from other programs' (the splash's busy rule,
        // #966). A process's cpu_usage is a percent of ONE core, so it is divided by the core count.
        self.last_busy = busy.clamp(0.0, 100.0);
        self.last_own = 0.0;
        (self.last_own, self.last_page) = self.own_shares(n_cpus);
        let processor = Metric {
            kind: "processor",
            score: score_processor(busy),
            detail: format!("{busy:.0}% busy across {n_cpus} cores"),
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
                score_memory(avail_frac, avail as f32 / (1u64 << 30) as f32)
            } else {
                Score::Unknown
            },
            detail: format!("{} / {} GiB free ({:.0}%)", gib(avail), gib(total), avail_frac * 100.0),
        };

        self.disks.refresh(false);
        let storage = self.score_working_disk();

        let gpu = match self.probe.read() {
            Some(r) => Metric {
                kind: "vram_pressure",
                score: r.score(),
                detail: r.describe(),
            },
            None => Metric {
                kind: "vram_pressure",
                score: Score::Unknown,
                detail: "no GPU probe on this platform".into(),
            },
        };

        Health {
            processor,
            memory,
            disk_free: storage,
            vram_pressure: gpu,
            available_memory: avail,
            cpu: CpuShares { busy: self.last_busy, own: self.last_own, own_page: self.last_page, holds_read_others: false },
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
                let free_gib = d.available_space() as f32 / (1u64 << 30) as f32;
                Metric {
                    kind: "disk_free",
                    score: score_storage(free_frac, free_gib),
                    detail: format!(
                        "{} / {} GiB free on {} ({:.0}%)",
                        gib(d.available_space()),
                        gib(d.total_space()),
                        d.mount_point().display(),
                        free_frac * 100.0
                    ),
                }
            }
            _ => Metric {
                kind: "disk_free",
                score: Score::Unknown,
                detail: format!("no disk found for {}", self.working_path.display()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    /// #1008 (JW 291a): the holds read the machine less Storylight's own share; the whole-machine score is unchanged.
    #[test]
    fn the_holds_read_the_machine_less_our_own_share() {
        let gb = 1u64 << 30;
        let mut h = health(score_processor(90.0).points().unwrap(), 3.0, 4.0, 4.0, 8 * gb);
        h.cpu = CpuShares { busy: 90.0, own: 40.0, own_page: 0.0, holds_read_others: true };
        assert_eq!(h.processor.score.band(), Band::Red, "the machine is red");
        assert_eq!(h.low_score().band(), Band::Red, "and so is the pill's whole-machine score");
        assert_eq!(h.holds_processor_score(), score_processor(50.0), "the holds read 90% less our 40%");
        assert_ne!(h.holds_processor_score().band(), Band::Red);
        h.cpu.holds_read_others = false;
        assert_eq!(h.holds_processor_score(), h.processor.score, "switch off: today's reading");
        h.cpu = CpuShares { busy: 90.0, own: 0.0, own_page: 0.0, holds_read_others: true };
        assert_eq!(h.holds_processor_score(), score_processor(90.0), "no share of ours: the same as the machine");
    }

    /// #1008 (Tech Lead's ruling): the page's share is shown as Storylight's but the holds subtract the exe's only.
    #[test]
    fn the_holds_ignore_the_pages_share() {
        let gb = 1u64 << 30;
        let mut h = health(score_processor(90.0).points().unwrap(), 3.0, 4.0, 4.0, 8 * gb);
        h.cpu = CpuShares { busy: 90.0, own: 10.0, own_page: 0.0, holds_read_others: true };
        let without_page = h.holds_processor_score();
        h.cpu.own_page = 30.0;
        assert_eq!(h.holds_processor_score(), without_page, "30% of page load changes nothing the holds read");
        assert_eq!(h.holds_processor_score(), score_processor(80.0));
        assert_eq!(h.cpu.storylight(), 40.0, "JW sees exe plus page as Storylight's");
        assert_eq!(h.cpu.others_shown(), 50.0, "and the rest as other programs'");
        assert_eq!(h.wait_line().as_deref(), Some("Waiting: the computer is busy (other programs are using 50% of the processor, Storylight 40%)."));
    }

    #[test]
    fn the_page_is_found_through_the_process_tree_not_by_name() {
        // 1 = us; 2, 3 are our children; 4 is 2's child; 5 is unrelated; 6's parent is 5; (1, 1) is a self-parented entry
        let pairs = [(1, 0), (2, 1), (3, 1), (4, 2), (5, 0), (6, 5), (1, 1)];
        let mut d = descendants(1, &pairs);
        d.sort();
        assert_eq!(d, vec![2, 3, 4]);
        assert!(descendants(9, &pairs).is_empty());
    }

    #[test]
    fn the_wait_line_names_other_programs_share_when_the_holds_read_it() {
        let gb = 1u64 << 30;
        let mut h = health(score_processor(90.0).points().unwrap(), 3.0, 4.0, 4.0, 8 * gb);
        h.cpu = CpuShares { busy: 90.0, own: 10.0, own_page: 0.0, holds_read_others: true };
        assert_eq!(h.wait_line().as_deref(), Some("Waiting: the computer is busy (other programs are using 80% of the processor, Storylight 10%)."));
        h.cpu = CpuShares { busy: 90.0, own: 60.0, own_page: 0.0, holds_read_others: true };
        assert_eq!(h.wait_line(), None, "ours alone does not hold the work");
        h.cpu.holds_read_others = false;
        assert_eq!(h.wait_line().as_deref(), Some("Waiting: the computer is busy (processor at 90%)."));
    }

    /// #1002: the cost harness's red floor is the health score's own processor term, not a copy: the same band at every busy %.
    #[test]
    fn processor_band_is_the_health_scores_own_processor_band() {
        for busy in 0..=100 {
            let b = busy as f32;
            assert_eq!(processor_band(b), score_processor(b).band(), "{busy}%");
        }
        assert_eq!(processor_band(95.0), Band::Red);
        assert_ne!(processor_band(31.0), Band::Red);
    }

    #[test]
    fn gib_is_shown_to_one_decimal_so_a_small_disk_does_not_read_zero() {
        assert_eq!(super::gib(15 * (1 << 30) + (1 << 29)), "15.5");
        assert_eq!(super::gib((1 << 29) as u64), "0.5", "half a GiB is not 0");
    }

    /// MSG-31: a relative working path never starts with any disk's mount point, so the
    /// storage health read Unknown; made absolute first, it matches.
    #[test]
    fn a_relative_working_path_is_made_absolute() {
        let a = super::absolute(std::path::PathBuf::from("."));
        assert!(a.is_absolute(), "{}", a.display());
        let already = std::env::temp_dir();
        assert_eq!(super::absolute(already.clone()), already);
    }

    use super::*;

    fn metric(kind: &'static str, points: f32) -> Metric {
        Metric { kind, score: Score::from_points(points), detail: String::new() }
    }
    fn health(processor: f32, memory: f32, gpu: f32, storage: f32, available: u64) -> Health {
        Health { processor: metric("processor", processor), memory: metric("memory", memory), disk_free: metric("disk_free", storage), vram_pressure: metric("vram_pressure", gpu), available_memory: available, cpu: CpuShares::default() }
    }

    /// #535: one plain line, worded from the worst unhealthy reading; none for a healthy machine.
    #[test]
    fn wait_line_names_the_machine_only_when_it_is_the_hold_up() {
        let gb = 1u64 << 30;
        assert_eq!(health(4.0, 3.0, 4.0, 4.0, 8 * gb).wait_line(), None, "healthy: no line");
        assert_eq!(health(2.0, 2.0, 2.0, 2.0, 8 * gb).wait_line(), None, "a C is not a wait");
        // 95% busy is below the ramp's end: score 0.
        assert_eq!(health(0.0, 3.0, 4.0, 4.0, 8 * gb).wait_line().as_deref(), Some("Waiting: the computer is busy (processor at 90%)."));
        // 50% busy: 4.0 * (1 - 40/80) = 2.0 is a C; 70% busy: score 1.0 is a D, orange.
        assert_eq!(health(1.0, 3.0, 4.0, 4.0, 8 * gb).wait_line().as_deref(), Some("Waiting: the computer is busy (processor at 70%)."));
        assert_eq!(health(4.0, 0.5, 4.0, 4.0, gb + gb / 5).wait_line().as_deref(), Some("Waiting: memory is low (1.2 GB free)."));
        assert_eq!(health(4.0, 3.0, 0.5, 4.0, 8 * gb).wait_line().as_deref(), Some("Waiting: graphics memory is nearly full."));
        assert_eq!(health(4.0, 3.0, 4.0, 0.0, 8 * gb).wait_line().as_deref(), Some("Waiting: the disk is nearly full."));
        // The worst one is named when several are unhealthy.
        assert_eq!(health(1.0, 0.2, 4.0, 4.0, gb).wait_line().as_deref(), Some("Waiting: memory is low (1.0 GB free)."));
        // An unreadable subsystem never makes a line.
        let mut h = health(4.0, 3.0, 4.0, 4.0, gb);
        h.vram_pressure.score = Score::Unknown;
        assert_eq!(h.wait_line(), None);
    }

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
        assert_eq!(Score::from_points(3.7).grade(), Some('A'));
        assert_eq!(Score::from_points(3.4).grade(), Some('B'));
        assert_eq!(Score::Unknown.grade(), None);
    }

    /// The letter is the app's one shared rule (`storylight_grade::letter`),
    /// the same the photo rubrics use: below 0.7 is an F, so 0.5 to 0.7 is not
    /// rounded up to a D.
    #[test]
    fn the_letter_is_the_shared_report_card_rule() {
        for p in [0.0_f32, 0.5, 0.6, 0.69, 0.7, 1.0, 1.49, 1.5, 2.49, 2.5, 3.49, 3.5, 4.0] {
            assert_eq!(Score::from_points(p).grade(), Some(storylight_grade::letter(p)), "at {p}");
        }
        assert_eq!(Score::from_points(0.6).grade(), Some('F'));
        // The colour band is the letter's colour, so the two never disagree.
        for p in [0.0_f32, 0.6, 0.7, 1.4, 1.5, 2.4, 2.5, 3.4, 3.5, 4.0] {
            let s = Score::from_points(p);
            let want = match s.grade().unwrap() {
                'A' => Band::Teal,
                'B' => Band::Green,
                'C' => Band::Yellow,
                'D' => Band::Orange,
                _ => Band::Red,
            };
            assert_eq!(s.band(), want, "at {p}");
        }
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
    fn bands_follow_the_score_table() {
        // A→teal, B→green, C→yellow, D→orange, F→red (README score table).
        assert_eq!(Score::from_points(4.0).band(), Band::Teal); // A
        assert_eq!(Score::from_points(3.5).band(), Band::Teal); // A− boundary
        assert_eq!(Score::from_points(3.0).band(), Band::Green); // B
        assert_eq!(Score::from_points(2.5).band(), Band::Green); // B− boundary
        assert_eq!(Score::from_points(2.0).band(), Band::Yellow); // C
        assert_eq!(Score::from_points(1.0).band(), Band::Orange); // D
        assert_eq!(Score::from_points(0.7).band(), Band::Orange); // D−
        assert_eq!(Score::from_points(0.6).band(), Band::Red); // below 0.7 = F
        assert_eq!(Score::Unknown.band(), Band::Unknown);
    }

    #[test]
    fn continuous_score_curves() {
        // CPU: optimal at idle, worst at saturation, linear between.
        assert_eq!(score_processor(0.0), Score::Points(4.0));
        assert_eq!(score_processor(90.0), Score::Points(0.0));
        assert_eq!(score_processor(50.0), Score::Points(2.0));
        // Memory: optimal with headroom, worst when nearly gone.
        assert_eq!(score_memory(0.9, 32.0), Score::Points(4.0));
        assert_eq!(score_memory(0.05, 0.4), Score::Points(0.0));
        // #47d: a roomy machine at a low percentage is NOT unhealthy. The case
        // that prompted this (JW, 2026-08-16): 3 GiB free at 24% used to score a
        // C on the fraction alone; the absolute term now carries it.
        let by_frac_only = Score::from_points(4.0 * ramp(0.24, 0.05, 0.40));
        assert!(matches!(by_frac_only, Score::Points(p) if p < 2.5), "premise: {by_frac_only:?}");
        match score_memory(0.24, 3.0) {
            Score::Points(p) => assert!(p > 2.5, "3 GiB free should not read as a C: {p}"),
            s => panic!("expected points, got {s:?}"),
        }
        // But a machine actually out of memory still reads low on both terms.
        match score_memory(0.06, 0.5) {
            Score::Points(p) => assert!(p < 1.0, "genuinely tight should read low: {p}"),
            s => panic!("expected points, got {s:?}"),
        }
        // Storage takes the better of a fraction ramp and an absolute-GiB ramp:
        // a small drive is judged by %, a big drive by its absolute free space.
        assert_eq!(score_storage(0.5, 0.0), Score::Points(4.0)); // small drive, plenty %
        assert_eq!(score_storage(0.01, 0.0), Score::Points(0.0)); // tiny, nearly full
        assert_eq!(score_storage(0.01, 500.0), Score::Points(4.0)); // huge, 500 GiB free
    }

    /// A sample carries the memory the OS reports available, in bytes: the decode
    /// store plans its budget from it, so 0 (or another unit) would shrink the
    /// store to the open photo. Read against the machine's own total and against
    /// the GiB the sample's own memory line reports from the same reading.
    #[test]
    fn a_sample_carries_the_available_memory_in_bytes() {
        let health = Monitor::new(std::env::temp_dir()).with_probe(Box::new(gpu::NullProbe)).sample();
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        let (available, total) = (health.available_memory, sys.total_memory());
        assert!(available > 0, "some memory is available");
        assert!(available <= total, "{available} available of {total}");
        let line_gib: f64 = health.memory.detail.split(" / ").next().unwrap().parse().unwrap();
        let gib = available as f64 / (1u64 << 30) as f64;
        assert!((gib - line_gib).abs() <= 0.1, "the sample's own line: {} for {gib}", health.memory.detail);
    }

    #[test]
    fn a_sample_reports_the_machines_busy_share_and_this_programs_own() {
        let mut m = Monitor::new(std::env::temp_dir());
        let _ = m.sample();
        std::thread::sleep(std::time::Duration::from_millis(250));
        let _ = m.sample();
        let (busy, own) = m.cpu_shares();
        assert!((0.0..=100.0).contains(&busy), "the machine's busy share is a percent ({busy})");
        assert!((0.0..=100.0).contains(&own), "this program's share of the machine is a percent ({own})");
    }

    /// What a sample costs the health thread, with this program's own CPU share in it (the splash's busy rule). Printed with --nocapture, with what sysinfo's
    /// per-process refresh would have cost (measured 11 ms for ONE process, 17 ms for all: why it is not used on Windows).
    #[test]
    #[ignore = "a short-window timing test: it fails when other builds load the machine (205 ms seen under two builds); run by hand with --ignored"]
    fn a_whole_sample_with_this_programs_own_cpu_share_stays_under_5_ms() {
        let mut m = Monitor::new(std::env::temp_dir());
        let _ = m.sample();
        let n = 40;
        let t = std::time::Instant::now();
        let mut system_only = std::time::Duration::ZERO;
        for _ in 0..n {
            std::thread::sleep(std::time::Duration::from_millis(30));
            let s = std::time::Instant::now();
            let _ = m.sample();
            system_only += s.elapsed();
        }
        let per_sample = system_only.as_secs_f64() * 1000.0 / n as f64;
        let mut sys = sysinfo::System::new();
        let pid = sysinfo::get_current_pid().unwrap();
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        let r = std::time::Instant::now();
        for _ in 0..n {
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        }
        let own = r.elapsed().as_secs_f64() * 1000.0 / n as f64;
        let all = {
            let mut s2 = sysinfo::System::new();
            s2.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
            let a = std::time::Instant::now();
            for _ in 0..5 {
                s2.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
            }
            a.elapsed().as_secs_f64() * 1000.0 / 5.0
        };
        let _ = t;
        println!("MEASURED: a whole sample() takes {per_sample:.2} ms; refreshing only this program's process {own:.3} ms; refreshing EVERY process {all:.2} ms");
        assert!(per_sample < 5.0, "a whole sample took {per_sample:.2} ms (this program's own share is read with GetProcessTimes, not sysinfo's {own:.1} ms per-process refresh)");
    }
}

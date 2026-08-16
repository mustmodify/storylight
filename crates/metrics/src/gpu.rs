//! The GPU probe seam.
//!
//! CPU, memory, and disk ride on `sysinfo`, which is cross-platform, so they
//! need no `cfg` branches. GPU utilisation and temperature have **no portable
//! Rust crate**, so they sit behind this trait: a `#[cfg(windows)]` DXGI-backed
//! implementation (VRAM budget via `IDXGIAdapter3::QueryVideoMemoryInfo`, and
//! later a vendor library such as NVML for temperature) and a stub returning
//! `None` everywhere else.
//!
//! A missing reading degrades to [`crate::Score::Unknown`], never an error and
//! never a fabricated middling score — so a Linux/macOS port compiles and runs
//! today with GPU health simply reported as unknown, and filling it in is a
//! contribution (add a backend here) rather than a rewrite. This matches the
//! project's "platform bits behind a seam" convention (DXGI swapchain, folder
//! watching, DirectML).
//!
//! The DXGI backend is implemented (see [`dxgi`], Windows-only): it reports VRAM
//! **budget pressure** (`CurrentUsage / Budget`) for the process it runs in, and
//! leaves utilisation and temperature `None` (no DXGI source — those want D3DKMT
//! counters or a vendor library like NVML, a later addition). It is kept
//! deliberately decoupled from `wgpu`/`pipeline` — it creates its own small DXGI
//! factory rather than borrowing the render device.

use crate::Score;

/// A single GPU reading. Every field is optional because a given backend may
/// expose some and not others (VRAM but not temperature, say).
#[derive(Clone, Debug, Default)]
pub struct GpuReading {
    /// Adapter name, for the readout ("NVIDIA GeForce RTX 2060"). Not scored.
    pub name: Option<String>,
    /// Utilisation, 0.0..=1.0.
    pub util: Option<f32>,
    /// Die temperature in °C.
    pub temp_c: Option<f32>,
    /// Fraction of the VRAM budget in use, 0.0..=1.0.
    pub vram_used_frac: Option<f32>,
}

impl GpuReading {
    /// Score this reading, worst-of whatever fields are present. Unknown if the
    /// reading carries no scorable field at all.
    pub fn score(&self) -> Score {
        let mut scores = Vec::new();
        if let Some(u) = self.util {
            scores.push(score_fraction_used(u));
        }
        if let Some(v) = self.vram_used_frac {
            scores.push(score_fraction_used(v));
        }
        if let Some(t) = self.temp_c {
            scores.push(score_temp(t));
        }
        crate::worst(scores)
    }

    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(u) = self.util {
            parts.push(format!("{:.0}% util", u * 100.0));
        }
        if let Some(v) = self.vram_used_frac {
            parts.push(format!("{:.0}% VRAM", v * 100.0));
        }
        if let Some(t) = self.temp_c {
            parts.push(format!("{t:.0}°C"));
        }
        let readings = if parts.is_empty() {
            "no scorable GPU fields".to_string()
        } else {
            parts.join(", ")
        };
        match &self.name {
            Some(n) => format!("{n} · {readings}"),
            None => readings,
        }
    }
}

/// A source of GPU readings. `read` returns `None` when no reading is available
/// (no probe on this OS, or a driver call failed this tick) — the caller maps
/// that to [`Score::Unknown`].
pub trait GpuProbe: Send {
    fn read(&self) -> Option<GpuReading>;
}

/// A probe that always returns `None`. The non-Windows default and the stand-in
/// for the not-yet-written DXGI backend.
pub struct NullProbe;

impl GpuProbe for NullProbe {
    fn read(&self) -> Option<GpuReading> {
        None
    }
}

/// The platform's default probe. On Windows this is the DXGI backend (VRAM
/// budget pressure); everywhere else — and on Windows if DXGI can't be reached —
/// it's [`NullProbe`], so GPU health reads as Unknown (excluded from the machine
/// score) rather than erroring.
pub fn default_probe() -> Box<dyn GpuProbe> {
    #[cfg(windows)]
    {
        if let Some(p) = dxgi::DxgiProbe::new() {
            return Box::new(p);
        }
    }
    Box::new(NullProbe)
}

/// The Windows DXGI backend: VRAM budget pressure via
/// `IDXGIAdapter3::QueryVideoMemoryInfo`.
///
/// What it reports is `CurrentUsage / Budget` on the adapter's local (dedicated)
/// memory segment — how close this process is to the VRAM allowance the OS
/// currently grants it. That is exactly the signal the good-neighbour rule wants
/// for GPU work: as Storylight's own VRAM use climbs toward the budget — or as
/// *other* apps take VRAM and the OS shrinks our budget in response — the
/// fraction rises and GPU chores should back off. Utilisation and temperature
/// are left `None`: neither has a DXGI source (they need D3DKMT performance
/// counters or a vendor library like NVML — a later addition), and the score is
/// worst-of-whatever-is-present, so VRAM-only is a valid reading.
///
/// Kept free of `wgpu`/`pipeline`: this creates its own lightweight DXGI factory
/// and never touches the render device.
#[cfg(windows)]
mod dxgi {
    use super::{GpuProbe, GpuReading};
    use windows::core::Interface; // brings `.cast()` into scope
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter3, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    };

    /// Holds the chosen adapter so each `read` is just one cheap query. The COM
    /// interface is free-threaded, so this is `Send` and lives happily on the
    /// health monitor thread.
    pub struct DxgiProbe {
        adapter: IDXGIAdapter3,
        name: String,
    }

    impl DxgiProbe {
        /// Pick the adapter with the most dedicated VRAM (the discrete GPU on a
        /// hybrid laptop), skipping the software/WARP renderer. Returns `None`
        /// if DXGI can't be reached or exposes no hardware adapter — the caller
        /// falls back to the null probe, so GPU health reads Unknown.
        pub fn new() -> Option<DxgiProbe> {
            unsafe {
                let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
                let mut best: Option<(IDXGIAdapter3, String, u64)> = None;
                let mut i = 0u32;
                while let Ok(adapter1) = factory.EnumAdapters1(i) {
                    i += 1;
                    let desc = match adapter1.GetDesc1() {
                        Ok(d) => d,
                        Err(_) => continue,
                    };
                    // Skip the Microsoft Basic Render Driver (software adapter).
                    if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                        continue;
                    }
                    let adapter3: IDXGIAdapter3 = match adapter1.cast() {
                        Ok(a) => a,
                        Err(_) => continue, // pre-Win10 adapter without Adapter3
                    };
                    let end = desc
                        .Description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.Description.len());
                    let name = String::from_utf16_lossy(&desc.Description[..end]);
                    let dedicated = desc.DedicatedVideoMemory as u64;
                    if best.as_ref().map_or(true, |(_, _, d)| dedicated > *d) {
                        best = Some((adapter3, name, dedicated));
                    }
                }
                best.map(|(adapter, name, _)| DxgiProbe { adapter, name })
            }
        }
    }

    impl GpuProbe for DxgiProbe {
        fn read(&self) -> Option<GpuReading> {
            // Local (dedicated) segment, node 0. A single adapter has one node;
            // multi-GPU nodes are out of scope for a health readout.
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            unsafe {
                self.adapter
                    .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
                    .ok()?
            };
            if info.Budget == 0 {
                return None; // no budget reported — treat as unreadable (Unknown)
            }
            let frac = (info.CurrentUsage as f32 / info.Budget as f32).clamp(0.0, 1.0);
            Some(GpuReading {
                name: Some(self.name.clone()),
                vram_used_frac: Some(frac),
                ..Default::default()
            })
        }
    }
}

// PLACEHOLDER thresholds, like the rest of the crate — not yet calibrated.

/// Score a "fraction in use" reading (utilisation or VRAM): more used = worse.
fn score_fraction_used(frac: f32) -> Score {
    Score::from_points(if frac < 0.50 {
        4.0
    } else if frac < 0.70 {
        3.0
    } else if frac < 0.85 {
        2.0
    } else if frac < 0.95 {
        1.0
    } else {
        0.0
    })
}

/// Score a die temperature: hotter = worse. Rough consumer-GPU bands.
fn score_temp(temp_c: f32) -> Score {
    Score::from_points(if temp_c < 60.0 {
        4.0
    } else if temp_c < 75.0 {
        3.0
    } else if temp_c < 83.0 {
        2.0
    } else if temp_c < 90.0 {
        1.0
    } else {
        0.0
    })
}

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
//! The DXGI backend is **not implemented yet** — the Windows probe is a stub
//! that also returns `None`. This file is the seam it will drop into, kept
//! deliberately decoupled from `wgpu`/`pipeline`: if the backend needs the
//! adapter's vendor, it should take it as a parameter, not depend on `pipeline`.

use crate::Score;

/// A single GPU reading. Every field is optional because a given backend may
/// expose some and not others (VRAM but not temperature, say).
#[derive(Clone, Debug, Default)]
pub struct GpuReading {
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
        if parts.is_empty() {
            "no scorable GPU fields".into()
        } else {
            parts.join(", ")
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

/// The platform's default probe. Windows will get a DXGI backend here; until
/// that lands, every platform returns [`NullProbe`] and GPU health reads as
/// Unknown (excluded from the machine score).
pub fn default_probe() -> Box<dyn GpuProbe> {
    // #[cfg(windows)] will branch to a DxgiProbe once implemented.
    Box::new(NullProbe)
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

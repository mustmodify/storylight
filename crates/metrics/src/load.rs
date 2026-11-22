//! Load readings: how BUSY the disk and the GPU are right now (#975).
//!
//! The scores in [`crate::Health`] say how much room there is: the "disk" score is free space and the GPU score is this process's
//! share of its video-memory budget. Neither moves when the disk is saturated or the GPU is working, which left the scheduling
//! decisions about the disk and the GPU with no signal (#974: the disk score read 4.0 in all 22,520 samples of three days).
//!
//! These are readings, not scores, and nothing gates on them: the health monitor logs them with its sample so a few days of
//! JW's own logs can show whether they should join the bands. On Windows they come from the performance counters Task Manager
//! reads (PDH): `\PhysicalDisk(*)\% Disk Time`, `\PhysicalDisk(*)\Avg. Disk Queue Length` and
//! `\GPU Engine(*)\Utilization Percentage`. A counter that is missing or errors reads `None`; nothing here panics.
//!
//! Read it on the monitor's own thread only: a PDH collection with the GPU engine counters can take several milliseconds.

use serde::Serialize;

/// One sample's load readings; `None` for what could not be read (no counter, the first sample after the query opens, an error).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct LoadReading {
    /// The busiest physical disk's busy time, percent (0 to 100).
    pub disk_busy: Option<f32>,
    /// The longest average queue of any physical disk (requests waiting; above about 1 per spindle is saturation).
    pub disk_queue: Option<f32>,
    /// The busiest GPU engine type's utilisation summed over every process, percent (0 to 100): what Task Manager shows as the GPU.
    pub gpu_busy: Option<f32>,
}

/// A source of load readings.
pub trait LoadProbe: Send {
    fn read(&mut self) -> LoadReading;
}

/// Reads nothing: the default off Windows, and when the counters cannot be opened.
pub struct NullLoad;

impl LoadProbe for NullLoad {
    fn read(&mut self) -> LoadReading {
        LoadReading::default()
    }
}

/// The platform's probe: PDH on Windows (a failure to open it gives [`NullLoad`]), nothing elsewhere.
pub fn default_load_probe() -> Box<dyn LoadProbe> {
    #[cfg(windows)]
    {
        if let Some(p) = pdh::PdhLoad::new() {
            return Box::new(p);
        }
    }
    Box::new(NullLoad)
}

/// The GPU's busy percent from `GPU Engine` instances: each instance name ends in `engtype_<Kind>` (3D, Copy, VideoDecode, ...); a
/// kind's load is the sum over every process's instance of it, and the GPU's is its busiest kind's, as Task Manager shows it.
/// Pure so it is tested without a GPU.
pub fn gpu_busy_from_instances(instances: &[(String, f64)]) -> Option<f32> {
    let mut by_kind: std::collections::BTreeMap<&str, f64> = std::collections::BTreeMap::new();
    for (name, v) in instances {
        let kind = name.rsplit_once("engtype_").map(|(_, k)| k)?;
        *by_kind.entry(kind).or_insert(0.0) += v.max(0.0);
    }
    by_kind.values().copied().fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v)))).map(|v| v.min(100.0) as f32)
}

/// The busiest of a counter's per-disk instances, leaving the `_Total` aggregate out (it sums the disks, so two half-busy disks
/// would read as one saturated one). Pure for the same reason.
pub fn busiest_disk(instances: &[(String, f64)]) -> Option<f32> {
    instances.iter().filter(|(n, _)| n != "_Total").map(|(_, v)| *v).fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v)))).map(|v| v as f32)
}

#[cfg(windows)]
mod pdh {
    use super::{busiest_disk, gpu_busy_from_instances, LoadProbe, LoadReading};
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W,
        PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    };

    /// A PDH query with its counters. The handles are plain values the PDH library guards itself; the probe lives on one thread.
    pub struct PdhLoad {
        query: PDH_HQUERY,
        disk_busy: Option<PDH_HCOUNTER>,
        disk_queue: Option<PDH_HCOUNTER>,
        gpu: Option<PDH_HCOUNTER>,
    }

    // SAFETY: the handles are opaque ids into PDH's own tables; the probe is moved to the monitor thread and used from there only.
    unsafe impl Send for PdhLoad {}

    impl PdhLoad {
        /// `None` when the query cannot be opened or no counter can be added (a Windows without the counters).
        pub fn new() -> Option<Self> {
            // SAFETY: plain PDH calls with valid out-pointers; every status is checked.
            unsafe {
                let mut query = PDH_HQUERY::default();
                if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                    return None;
                }
                let add = |path: PCWSTR| {
                    let mut c = PDH_HCOUNTER::default();
                    (PdhAddEnglishCounterW(query, path, 0, &mut c) == 0).then_some(c)
                };
                let probe = Self {
                    query,
                    disk_busy: add(w!("\\PhysicalDisk(*)\\% Disk Time")),
                    disk_queue: add(w!("\\PhysicalDisk(*)\\Avg. Disk Queue Length")),
                    gpu: add(w!("\\GPU Engine(*)\\Utilization Percentage")),
                };
                if probe.disk_busy.is_none() && probe.disk_queue.is_none() && probe.gpu.is_none() {
                    return None; // Drop closes the query
                }
                let _ = PdhCollectQueryData(query); // the first collection only sets the baseline the rates are measured from
                Some(probe)
            }
        }

        /// A counter's instances as (name, value) pairs, valid ones only.
        fn instances(counter: PDH_HCOUNTER) -> Option<Vec<(String, f64)>> {
            // SAFETY: the buffer is sized by PDH's own answer to a size query and kept 8-aligned (a Vec<u64>); the items and the names they
            // point to live in that buffer, and are read before it drops.
            unsafe {
                let (mut bytes, mut count) = (0u32, 0u32);
                let st = PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None);
                if st != PDH_MORE_DATA || bytes == 0 {
                    return None;
                }
                let mut buf = vec![0u64; (bytes as usize).div_ceil(8) + 1];
                let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
                if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, Some(items)) != 0 {
                    return None;
                }
                let mut out = Vec::with_capacity(count as usize);
                for i in 0..count as usize {
                    let item = &*items.add(i);
                    // a status of 0 (valid) or 1 (new data) is a usable value
                    if item.FmtValue.CStatus > 1 || item.szName.is_null() {
                        continue;
                    }
                    out.push((item.szName.to_string().unwrap_or_default().to_ascii_lowercase(), item.FmtValue.Anonymous.doubleValue));
                }
                Some(out)
            }
        }
    }

    impl Drop for PdhLoad {
        fn drop(&mut self) {
            // SAFETY: the query was opened by `new` and is closed once.
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }

    impl LoadProbe for PdhLoad {
        fn read(&mut self) -> LoadReading {
            // SAFETY: a plain PDH call on the query `new` opened.
            if unsafe { PdhCollectQueryData(self.query) } != 0 {
                return LoadReading::default();
            }
            let mut r = LoadReading::default();
            if let Some(i) = self.disk_busy.and_then(Self::instances) {
                r.disk_busy = busiest_disk(&i).map(|v| v.clamp(0.0, 100.0));
            }
            if let Some(i) = self.disk_queue.and_then(Self::instances) {
                r.disk_queue = busiest_disk(&i).map(|v| v.max(0.0));
            }
            if let Some(i) = self.gpu.and_then(Self::instances) {
                r.gpu_busy = gpu_busy_from_instances(&i);
            }
            r
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(v: &[(&str, f64)]) -> Vec<(String, f64)> {
        v.iter().map(|(n, x)| (n.to_string(), *x)).collect()
    }

    /// Task Manager's GPU figure: the busiest engine kind, each kind summed over the processes using it.
    #[test]
    fn the_gpu_is_its_busiest_engine_kind_summed_over_the_processes() {
        let i = named(&[
            ("pid_10_luid_0x0_0x1_phys_0_eng_0_engtype_3d", 30.0),
            ("pid_11_luid_0x0_0x1_phys_0_eng_0_engtype_3d", 25.0),
            ("pid_10_luid_0x0_0x1_phys_0_eng_3_engtype_copy", 40.0),
        ]);
        assert_eq!(gpu_busy_from_instances(&i), Some(55.0), "3d: 30 + 25 beats copy: 40");
        assert_eq!(gpu_busy_from_instances(&named(&[("pid_1_engtype_3d", 80.0), ("pid_2_engtype_3d", 90.0)])), Some(100.0), "capped at 100");
        assert_eq!(gpu_busy_from_instances(&[]), None, "no instance, no reading");
        assert_eq!(gpu_busy_from_instances(&named(&[("not an engine name", 5.0)])), None, "a name that is not an engine is not guessed at");
    }

    /// The `_Total` disk sums the disks: it is left out, so two half-busy disks do not read as one saturated one.
    #[test]
    fn the_disk_is_its_busiest_disk_and_the_total_is_left_out() {
        assert_eq!(busiest_disk(&named(&[("0 c:", 20.0), ("1 e:", 60.0), ("_Total", 80.0)])), Some(60.0));
        assert_eq!(busiest_disk(&named(&[("_Total", 80.0)])), None);
        assert_eq!(busiest_disk(&[]), None);
    }

    /// A probe that cannot read gives no numbers and does not panic.
    #[test]
    fn a_probe_that_reads_nothing_gives_none_everywhere() {
        assert_eq!(NullLoad.read(), LoadReading::default());
    }

    /// #975, on Windows with the real counters: a large write into a temp folder of the test's own moves the disk's busy time and queue
    /// well above what the idle machine reads, and the reading comes back in a few milliseconds. (Never a photo drive's folder.)
    #[cfg(windows)]
    #[test]
    #[ignore = "known load: 6 GiB write; run by hand"]
    fn a_big_write_shows_in_the_disk_readings_and_a_reading_is_quick() {
        let mut probe = default_load_probe();
        let dir = std::env::temp_dir().join(format!("storylight-load-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let idle = (0..4).map(|_| { std::thread::sleep(std::time::Duration::from_millis(300)); probe.read() }).collect::<Vec<_>>();
        let idle_busy = idle.iter().filter_map(|r| r.disk_busy).fold(0.0f32, f32::max);
        if idle.iter().all(|r| r.disk_busy.is_none()) {
            eprintln!("skipping: this machine gives no PhysicalDisk counters");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let writer = {
            let dir = dir.clone();
            std::thread::spawn(move || {
                use std::io::Write;
                let block = vec![0x5Au8; 8 << 20];
                for n in 0..3 {
                    let mut f = std::fs::File::create(dir.join(format!("w{n}.bin"))).unwrap();
                    for _ in 0..256 {
                        f.write_all(&block).unwrap(); // 2 GiB a file
                    }
                    f.sync_all().unwrap();
                }
            })
        };
        let mut loaded = Vec::new();
        let mut slowest = std::time::Duration::ZERO;
        while !writer.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let t = std::time::Instant::now();
            loaded.push(probe.read());
            slowest = slowest.max(t.elapsed());
        }
        writer.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let busy = loaded.iter().filter_map(|r| r.disk_busy).fold(0.0f32, f32::max);
        let queue = loaded.iter().filter_map(|r| r.disk_queue).fold(0.0f32, f32::max);
        eprintln!("LOAD idle disk_busy max {idle_busy:.1}; under a 6 GiB write: disk_busy max {busy:.1}, disk_queue max {queue:.2}, slowest reading {slowest:?}, {} readings", loaded.len());
        assert!(busy > idle_busy + 20.0 || busy >= 60.0, "the write is visible: idle {idle_busy}, loaded {busy}");
        assert!(slowest < std::time::Duration::from_millis(500), "a reading must not stall the monitor: {slowest:?}");
    }

    /// #975, on Windows with a GPU: a compute loop of the test's own moves the GPU's busy reading well above idle. Skips with no adapter
    /// (the counters need a real one).
    #[cfg(windows)]
    #[test]
    #[ignore = "known load: GPU loop; run by hand"]
    fn a_compute_loop_shows_in_the_gpu_reading() {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor { backends: wgpu::Backends::DX12, ..Default::default() });
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())) else {
            eprintln!("skipping: no GPU device");
            return;
        };
        let mut probe = default_load_probe();
        let idle_gpu = (0..4).map(|_| { std::thread::sleep(std::time::Duration::from_millis(300)); probe.read() }).filter_map(|r| r.gpu_busy).fold(0.0f32, f32::max);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("load-test"),
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var<storage, read_write> out: array<f32>;
                 @compute @workgroup_size(256) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
                     var x = f32(id.x);
                     for (var i = 0u; i < 100000u; i++) { x = fma(x, 1.0000001, 0.5); }
                     out[id.x] = x;
                 }"
                .into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None, layout: None, module: &shader, entry_point: Some("main"), compilation_options: Default::default(), cache: None,
        });
        let buf = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 4 * 256 * 4096, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None, layout: &pipeline.get_bind_group_layout(0), entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
        });
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker = {
            let (stop, device, queue) = (stop.clone(), device.clone(), queue.clone());
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let mut enc = device.create_command_encoder(&Default::default());
                    {
                        let mut pass = enc.begin_compute_pass(&Default::default());
                        pass.set_pipeline(&pipeline);
                        pass.set_bind_group(0, &bind, &[]);
                        pass.dispatch_workgroups(4096, 1, 1);
                    }
                    queue.submit([enc.finish()]);
                    device.poll(wgpu::PollType::Wait).ok(); // one dispatch at a time: no single submit runs for long
                }
            })
        };
        let mut loaded = Vec::new();
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(300));
            loaded.push(probe.read().gpu_busy);
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        worker.join().unwrap();
        if loaded.iter().all(|v| v.is_none()) {
            eprintln!("skipping: this machine gives no GPU Engine counters");
            return;
        }
        let busy = loaded.iter().flatten().copied().fold(0.0f32, f32::max);
        eprintln!("LOAD idle gpu_busy max {idle_gpu:.1}; under a compute loop {busy:.1}");
        assert!(busy > idle_gpu + 20.0 || busy >= 50.0, "the loop is visible: idle {idle_gpu}, loaded {busy}");
    }
}

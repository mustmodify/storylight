//! ONNX Runtime sessions, and the choice of execution provider.
//!
//! Every model in this crate is opened through [`open`], so the rest of the
//! code never names a GPU API. Today the GPU path is ONNX Runtime's DirectML
//! execution provider (any DirectX 12 GPU on Windows: NVIDIA, AMD, Intel). If
//! it can't be registered or the model can't be built for it, the session is
//! built for the CPU instead, and the reason is kept in [`Opened::note`].
//! Moving to a different provider later (Windows ML's, or a vendor's) changes
//! this file only.

use std::path::Path;
use std::sync::Once;
use std::time::Instant;

use anyhow::{anyhow, Result};
use ort::ep::{self, ExecutionProvider};
use ort::session::Session;

/// What the caller asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// The GPU if it works, else the CPU.
    Gpu,
    /// The CPU only.
    Cpu,
}

impl Want {
    /// The one reader of `STORYLIGHT_VISION_PROVIDER` (#191): `cpu` forces the CPU, `gpu` or `directml` asks for the GPU, and unset or any
    /// other value means `default`. Each caller names its own default, as measured for what it runs: the subject detectors default to
    /// the CPU (a real pass was no faster on DirectML, docs/design/person-detection-trial.md), the AI masks to the GPU. The provider is
    /// not part of a record's models id: it is the same model and weights, so an output that differs by provider is a bug, not a label.
    pub fn from_env_or(default: Want) -> Self {
        Self::from_setting(std::env::var("STORYLIGHT_VISION_PROVIDER").ok().as_deref(), default)
    }

    /// [`Want::from_env_or`] on a setting already read.
    pub fn from_setting(setting: Option<&str>, default: Want) -> Self {
        match setting {
            Some(v) if v.eq_ignore_ascii_case("cpu") => Want::Cpu,
            Some(v) if v.eq_ignore_ascii_case("gpu") || v.eq_ignore_ascii_case("directml") => Want::Gpu,
            _ => default,
        }
    }

    /// The AI masks' provider: the GPU unless `STORYLIGHT_VISION_PROVIDER=cpu` (see [`Want::from_env_or`]).
    pub fn from_env() -> Self {
        Self::from_env_or(Want::Gpu)
    }
}

#[cfg(test)]
mod want_tests {
    use super::Want;

    /// #191: one reading of the setting, each caller's own default when it says nothing useful.
    #[test]
    fn the_setting_picks_the_provider_and_an_unset_one_takes_the_callers_default() {
        for default in [Want::Cpu, Want::Gpu] {
            assert_eq!(Want::from_setting(None, default), default, "unset: the caller's default");
            assert_eq!(Want::from_setting(Some(""), default), default, "empty: the caller's default");
            assert_eq!(Want::from_setting(Some("tpu"), default), default, "unknown: the caller's default");
            assert_eq!(Want::from_setting(Some("cpu"), default), Want::Cpu);
            assert_eq!(Want::from_setting(Some("CPU"), default), Want::Cpu, "any case");
            assert_eq!(Want::from_setting(Some("gpu"), default), Want::Gpu);
            assert_eq!(Want::from_setting(Some("DirectML"), default), Want::Gpu);
        }
    }
}

/// The provider a session actually runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Active {
    DirectMl,
    Cpu,
}

impl Active {
    pub fn label(&self) -> &'static str {
        match self {
            Active::DirectMl => "directml",
            Active::Cpu => "cpu",
        }
    }
}

/// The providers to try, in order, for `want`, given whether this build of
/// ONNX Runtime has DirectML at all. The CPU is always last, so there is
/// always something to fall back to.
pub fn plan(want: Want, directml_built: bool) -> Vec<Active> {
    match want {
        Want::Gpu if directml_built => vec![Active::DirectMl, Active::Cpu],
        _ => vec![Active::Cpu],
    }
}

/// An open model.
pub struct Opened {
    pub session: Session,
    pub active: Active,
    /// Why an earlier provider in the plan was skipped, if one was.
    pub note: Option<String>,
    /// Time to build the session (load, optimise, compile for the provider).
    pub create_ms: f64,
}

/// Options for [`open`]. `dml_device` pins a DirectML adapter index (tests use
/// a non-existent one to force the fallback); `None` lets DirectML pick the
/// high-performance GPU. `dims` fixes a model's named dynamic dimensions
/// (e.g. `("height", 640)`): DirectML compiles for the known shape once
/// instead of handling an unknown one on every run.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenOptions {
    pub dml_device: Option<i32>,
    pub dims: &'static [(&'static str, i64)],
    /// Refuse a GPU session that would run any node on the CPU (ONNX
    /// Runtime's `session.disable_cpu_ep_fallback`), so a partly-CPU graph
    /// shows up as a fallback with the reason instead of running slowly.
    pub strict_gpu: bool,
    /// ONNX Runtime's intra-op thread count; 0 keeps its default (one per
    /// physical core). 1 runs every operator on the calling thread, so the
    /// model runs at that thread's OS priority and no extra threads exist.
    pub intra_threads: usize,
    /// Turn off ONNX Runtime's spin-waiting between operators (its threads
    /// otherwise spin a little while idle, burning CPU another program could use).
    pub no_spin: bool,
    /// Run first on every thread ONNX Runtime starts for the session, before
    /// it does any work: how a caller puts the session's threads at its own
    /// priority (a chore's are the lowest). None leaves ONNX Runtime's threads
    /// at normal priority.
    pub on_thread_start: Option<fn()>,
}

/// Starts ONNX Runtime's session threads as plain OS threads that run the
/// caller's hook first.
struct HookedThreads(fn());

impl ort::environment::ThreadManager for HookedThreads {
    type Thread = std::thread::JoinHandle<()>;

    fn create(&self, work: impl FnOnce() + Send + 'static) -> ort::Result<Self::Thread> {
        let hook = self.0;
        storylight_threads::spawn_named("ort-thread", storylight_threads::Kind::Worker, storylight_threads::Prio::Normal, move || {
            hook();
            work();
        })
        .map_err(|e| ort::Error::new(e.to_string()))
    }

    fn join(thread: Self::Thread) -> ort::Result<()> {
        let _ = thread.join();
        Ok(())
    }
}

static INIT: Once = Once::new();

/// Set up the ONNX Runtime environment once per process (telemetry off).
pub fn init() {
    INIT.call_once(|| {
        let _ = ort::init().with_name("storylight-vision").with_telemetry(false).commit();
    });
}

fn err<R>(e: ort::Error<R>) -> anyhow::Error {
    anyhow!("{e}")
}

/// Whether this ONNX Runtime build includes the DirectML provider. Says
/// nothing about whether a usable GPU is present; [`open`] finds that out.
pub fn directml_built() -> bool {
    init();
    ep::DirectML::default().is_available().unwrap_or(false)
}

/// Open `model` for `want`, falling back along [`plan`].
pub fn open(model: &Path, want: Want, opts: OpenOptions) -> Result<Opened> {
    init();
    let mut notes: Vec<String> = Vec::new();
    for active in plan(want, directml_built()) {
        let t = Instant::now();
        match build(model, active, opts) {
            Ok(session) => {
                return Ok(Opened {
                    session,
                    active,
                    note: if notes.is_empty() { None } else { Some(notes.join("; ")) },
                    create_ms: t.elapsed().as_secs_f64() * 1000.0,
                })
            }
            Err(e) => notes.push(format!("{} failed: {e}", active.label())),
        }
    }
    if want == Want::Gpu && !directml_built() {
        notes.insert(0, "directml not in this ONNX Runtime build".into());
    }
    Err(anyhow!("could not open {}: {}", model.display(), notes.join("; ")))
}

fn build(model: &Path, active: Active, opts: OpenOptions) -> Result<Session> {
    let mut b = Session::builder().map_err(err)?;
    for (name, size) in opts.dims {
        b = b.with_dimension_override(*name, *size).map_err(err)?;
    }
    if opts.intra_threads > 0 {
        b = b.with_intra_threads(opts.intra_threads).map_err(err)?;
    }
    if opts.no_spin {
        b = b.with_intra_op_spinning(false).map_err(err)?.with_inter_op_spinning(false).map_err(err)?;
    }
    if let Some(hook) = opts.on_thread_start {
        b = b.with_independent_thread_pool().map_err(err)?.with_thread_manager(HookedThreads(hook)).map_err(err)?;
    }
    if active == Active::DirectMl {
        let mut dml = ep::DirectML::default().with_performance_preference(ep::directml::PerformancePreference::HighPerformance);
        if let Some(id) = opts.dml_device {
            dml = dml.with_device_id(id);
        }
        // DirectML needs memory-pattern optimisation off and sequential
        // execution (ONNX Runtime's DirectML notes).
        b = b
            .with_memory_pattern(false)
            .map_err(err)?
            .with_parallel_execution(false)
            .map_err(err)?
            .with_execution_providers([dml.build().error_on_failure()])
            .map_err(err)?;
        if opts.strict_gpu {
            b = b.with_config_entry("session.disable_cpu_ep_fallback", "1").map_err(err)?;
        }
    }
    b.commit_from_file(model).map_err(err)
}

/// The hardware devices ONNX Runtime discovered, one line each
/// (`<provider>: <vendor> <type> (<id>)`), for the trial report.
pub fn describe_devices() -> Vec<String> {
    init();
    let Ok(env) = ort::environment::Environment::current() else { return vec!["(no environment)".into()] };
    env.devices()
        .map(|d| {
            let hw = d.hardware_device();
            format!(
                "{}: {} {:?} ({})",
                d.ep().unwrap_or("?"),
                hw.vendor().unwrap_or("?"),
                hw.ty(),
                hw.id()
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_tries_directml_then_cpu_when_built_with_it() {
        assert_eq!(plan(Want::Gpu, true), vec![Active::DirectMl, Active::Cpu]);
    }

    #[test]
    fn plan_is_cpu_only_without_directml_or_when_cpu_is_asked_for() {
        assert_eq!(plan(Want::Gpu, false), vec![Active::Cpu]);
        assert_eq!(plan(Want::Cpu, true), vec![Active::Cpu]);
    }

    /// A one-node ONNX model (`y = Identity(x)`, x: float[2]), hand-encoded
    /// as protobuf so the test needs no model file.
    fn identity_model() -> Vec<u8> {
        fn varint(mut v: u64, out: &mut Vec<u8>) {
            loop {
                let b = (v & 0x7f) as u8;
                v >>= 7;
                if v == 0 {
                    out.push(b);
                    break;
                }
                out.push(b | 0x80);
            }
        }
        fn field_bytes(field: u32, bytes: &[u8], out: &mut Vec<u8>) {
            varint(((field << 3) | 2) as u64, out);
            varint(bytes.len() as u64, out);
            out.extend_from_slice(bytes);
        }
        fn field_varint(field: u32, v: u64, out: &mut Vec<u8>) {
            varint((field << 3) as u64, out);
            varint(v, out);
        }
        // ValueInfoProto { name, type: TypeProto { tensor_type { elem_type: FLOAT, shape { dim { dim_value: 2 } } } } }
        let value_info = |name: &str| {
            let mut dim = Vec::new();
            field_varint(1, 2, &mut dim);
            let mut shape = Vec::new();
            field_bytes(1, &dim, &mut shape);
            let mut tensor = Vec::new();
            field_varint(1, 1, &mut tensor);
            field_bytes(2, &shape, &mut tensor);
            let mut ty = Vec::new();
            field_bytes(1, &tensor, &mut ty);
            let mut vi = Vec::new();
            field_bytes(1, name.as_bytes(), &mut vi);
            field_bytes(2, &ty, &mut vi);
            vi
        };
        let mut node = Vec::new();
        field_bytes(1, b"x", &mut node);
        field_bytes(2, b"y", &mut node);
        field_bytes(4, b"Identity", &mut node);
        let mut graph = Vec::new();
        field_bytes(1, &node, &mut graph);
        field_bytes(2, b"g", &mut graph);
        field_bytes(11, &value_info("x"), &mut graph);
        field_bytes(12, &value_info("y"), &mut graph);
        let mut opset = Vec::new();
        field_bytes(1, b"", &mut opset);
        field_varint(2, 13, &mut opset);
        let mut model = Vec::new();
        field_varint(1, 8, &mut model); // ir_version
        field_bytes(7, &graph, &mut model);
        field_bytes(8, &opset, &mut model);
        model
    }

    fn model_file(test: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("storylight-vision-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("identity.onnx");
        std::fs::write(&p, identity_model()).unwrap();
        p
    }

    fn run_identity(s: &mut Session) -> Vec<f32> {
        let x = ort::value::Tensor::from_array(([2usize], vec![1.5f32, -2.0])).unwrap();
        let out = s.run(ort::inputs!["x" => x]).unwrap();
        out["y"].try_extract_tensor::<f32>().unwrap().1.to_vec()
    }

    #[test]
    fn cpu_session_runs_a_model() {
        let p = model_file("cpu");
        let mut o = open(&p, Want::Cpu, OpenOptions::default()).unwrap();
        assert_eq!(o.active, Active::Cpu);
        assert!(o.note.is_none());
        assert_eq!(run_identity(&mut o.session), vec![1.5, -2.0]);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    /// DirectML on an adapter that doesn't exist must not fail the open: the
    /// session falls back to the CPU and says why. On a machine whose ONNX
    /// Runtime has no DirectML at all, the plan is CPU-only and the same
    /// assertions hold except the note.
    #[test]
    fn unusable_directml_falls_back_to_cpu() {
        let p = model_file("fallback");
        let mut o = open(&p, Want::Gpu, OpenOptions { dml_device: Some(9999), ..Default::default() }).unwrap();
        assert_eq!(o.active, Active::Cpu, "note: {:?}", o.note);
        if directml_built() {
            let note = o.note.clone().unwrap_or_default();
            assert!(note.starts_with("directml failed"), "note: {note}");
        } else {
            eprintln!("SKIP (partly): this ONNX Runtime build has no DirectML; checked the CPU-only plan");
        }
        assert_eq!(run_identity(&mut o.session), vec![1.5, -2.0]);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    /// Whichever provider the GPU request lands on, the model runs. Prints
    /// which one, since that depends on the machine.
    #[test]
    fn gpu_request_opens_on_some_provider() {
        let p = model_file("gpu");
        let mut o = open(&p, Want::Gpu, OpenOptions::default()).unwrap();
        eprintln!("gpu request -> {} (note: {:?})", o.active.label(), o.note);
        assert_eq!(run_identity(&mut o.session), vec![1.5, -2.0]);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}

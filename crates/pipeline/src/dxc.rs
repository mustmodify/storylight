//! Which shader compiler DX12 uses (#969).
//!
//! wgpu compiles the display pipeline's shaders with FXC unless it is given Microsoft's DXC. Measured on JW's machine: a start-up
//! of 8.5 to 12 s with FXC (optimised) against 0.8 to 1.5 s with DXC, and no visible change in the picture (at most 1/255 on 0.01% of
//! the bytes). So this looks for the two files DXC is made of, `dxcompiler.dll` and `dxil.dll`, in two places and takes the first
//! pair it finds whose SHA-256 is one we measured:
//!
//! 1. beside the exe (shipped with the app, if that is decided);
//! 2. the installed Windows SDK's `bin\<version>\x64`, found at run time (newest version first); nothing is copied from it.
//!
//! If neither has a verified pair the compiler is FXC, which works everywhere: never a hard failure. The choice and why is one
//! line in [`Choice::note`], logged once at start-up.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The SDK 10.0.26100.0 pair measured on JW's machine (#969): `dxcompiler.dll` then `dxil.dll`. Another version is not used until
/// it is measured and added here: an unknown compiler is not loaded into the process.
pub const KNOWN_DXC: &[(&str, &str)] = &[(
    "78b5e21a91707b4a567ef281a519c52a45b709561202f54c5ad79c5a315847ed",
    "77e039c905030a641e53658a008b74e90635a5ea9b6b79eabd0f2003bdfca59a",
)];

/// Where a pair was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    BesideExe,
    Sdk,
}

/// The compiler chosen: a verified DXC pair, or FXC (`dxc: None`), and the one line saying which and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub dxc: Option<(Source, PathBuf, PathBuf)>,
    pub note: String,
}

/// What [`choose`] looks at, so each step is tested with a stub and no real files.
pub trait Env {
    /// The folder the exe is in.
    fn exe_dir(&self) -> Option<PathBuf>;
    /// The SDK's `x64` bin folders, newest version first (empty with no SDK).
    fn sdk_dirs(&self) -> Vec<PathBuf>;
    /// The lower-case hex SHA-256 of the file, or None when it is absent or unreadable.
    fn sha256(&self, path: &Path) -> Option<String>;
}

fn verified(env: &dyn Env, dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let (c, i) = (dir.join("dxcompiler.dll"), dir.join("dxil.dll"));
    let (hc, hi) = (env.sha256(&c)?, env.sha256(&i)?);
    KNOWN_DXC.iter().any(|(kc, ki)| *kc == hc && *ki == hi).then_some((c, i))
}

/// The first verified pair, beside the exe and then in the SDK, else FXC.
pub fn choose(env: &dyn Env) -> Choice {
    let mut skipped = Vec::new();
    if let Some(dir) = env.exe_dir() {
        match verified(env, &dir) {
            Some((c, i)) => return Choice { note: format!("shader compiler: DXC from beside the exe ({})", dir.display()), dxc: Some((Source::BesideExe, c, i)) },
            None if env.sha256(&dir.join("dxcompiler.dll")).is_some() => skipped.push("a dxcompiler.dll beside the exe is not a version we measured".to_string()),
            None => {}
        }
    }
    let sdk = env.sdk_dirs();
    for dir in &sdk {
        if let Some((c, i)) = verified(env, dir) {
            return Choice { note: format!("shader compiler: DXC from the Windows SDK ({})", dir.display()), dxc: Some((Source::Sdk, c, i)) };
        }
    }
    skipped.push(if sdk.is_empty() { "no Windows SDK found".to_string() } else { format!("{} Windows SDK folder(s) without a DXC pair we measured", sdk.len()) });
    Choice { dxc: None, note: format!("shader compiler: FXC (slower start-up): {}", skipped.join("; ")) }
}

/// The real environment: the running exe's folder, `%ProgramFiles(x86)%\Windows Kits\10\bin\<version>\x64`, and a SHA-256 of the file.
struct RealEnv;

impl Env for RealEnv {
    fn exe_dir(&self) -> Option<PathBuf> {
        std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
    }
    fn sdk_dirs(&self) -> Vec<PathBuf> {
        let Some(pf) = std::env::var_os("ProgramFiles(x86)").or_else(|| std::env::var_os("ProgramFiles")) else { return Vec::new() };
        let bin = PathBuf::from(pf).join("Windows Kits").join("10").join("bin");
        let mut versions: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(&bin)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let v: Vec<u32> = name.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
                Some((v, e.path().join("x64")))
            })
            .collect();
        versions.sort_by(|a, b| b.0.cmp(&a.0));
        versions.into_iter().map(|(_, p)| p).collect()
    }
    fn sha256(&self, path: &Path) -> Option<String> {
        let mut f = std::fs::File::open(path).ok()?;
        let mut h = Sha256::new();
        std::io::copy(&mut f, &mut h).ok()?;
        Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// The choice on this machine, made once (the hashing reads about 16 MB).
pub fn choice() -> &'static Choice {
    static CHOICE: OnceLock<Choice> = OnceLock::new();
    CHOICE.get_or_init(|| choose(&RealEnv))
}

/// The compiler to give wgpu's DX12 backend.
pub fn dx12_compiler() -> wgpu::Dx12Compiler {
    match &choice().dxc {
        Some((_, c, i)) => wgpu::Dx12Compiler::DynamicDxc {
            dxc_path: c.to_string_lossy().into_owned(),
            dxil_path: i.to_string_lossy().into_owned(),
            max_shader_model: wgpu::DxcShaderModel::V6_7,
        },
        None => wgpu::Dx12Compiler::Fxc,
    }
}

/// The instance flags every viewport uses: the build's usual validation, but never `DEBUG`, which makes both compilers emit
/// unoptimised shaders (`-Od`, `SKIP_OPTIMIZATION`): that alone made a draw about 5x slower in JW's builds (#969).
pub fn instance_flags() -> wgpu::InstanceFlags {
    wgpu::InstanceFlags::default().difference(wgpu::InstanceFlags::DEBUG)
}

/// The instance for a DX12 viewport: DX12 only (HDR's colour space is DXGI-only in wgpu), our compiler choice, our flags.
pub fn dx12_instance() -> wgpu::Instance {
    wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        flags: instance_flags(),
        backend_options: wgpu::BackendOptions { dx12: wgpu::Dx12BackendOptions { shader_compiler: dx12_compiler() }, ..Default::default() },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A stub environment: which folders exist, and the hash of each file in them.
    struct Stub {
        exe: Option<PathBuf>,
        sdk: Vec<PathBuf>,
        hashes: HashMap<PathBuf, String>,
    }

    impl Env for Stub {
        fn exe_dir(&self) -> Option<PathBuf> {
            self.exe.clone()
        }
        fn sdk_dirs(&self) -> Vec<PathBuf> {
            self.sdk.clone()
        }
        fn sha256(&self, p: &Path) -> Option<String> {
            self.hashes.get(p).cloned()
        }
    }

    fn pair(h: &mut HashMap<PathBuf, String>, dir: &str, good: bool) {
        let (c, i) = KNOWN_DXC[0];
        h.insert(PathBuf::from(dir).join("dxcompiler.dll"), if good { c.into() } else { "00".repeat(32) });
        h.insert(PathBuf::from(dir).join("dxil.dll"), i.into());
    }

    #[test]
    fn a_verified_pair_beside_the_exe_is_taken_first() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "exe", true);
        pair(&mut hashes, "sdk", true);
        let c = choose(&Stub { exe: Some("exe".into()), sdk: vec!["sdk".into()], hashes });
        assert_eq!(c.dxc.as_ref().map(|d| d.0), Some(Source::BesideExe), "{}", c.note);
    }

    #[test]
    fn with_none_beside_the_exe_the_newest_sdk_pair_is_taken() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "sdk_old", true);
        pair(&mut hashes, "sdk_new", true);
        let c = choose(&Stub { exe: Some("exe".into()), sdk: vec!["sdk_new".into(), "sdk_old".into()], hashes });
        let (src, comp, _) = c.dxc.expect("an SDK pair");
        assert_eq!((src, comp), (Source::Sdk, PathBuf::from("sdk_new").join("dxcompiler.dll")));
    }

    /// A dll of a version we did not measure is never loaded: beside the exe it is skipped (and said so), and the SDK is tried next.
    #[test]
    fn an_unmeasured_dll_beside_the_exe_is_skipped_for_the_sdk() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "exe", false);
        pair(&mut hashes, "sdk", true);
        let c = choose(&Stub { exe: Some("exe".into()), sdk: vec!["sdk".into()], hashes });
        assert_eq!(c.dxc.as_ref().map(|d| d.0), Some(Source::Sdk), "{}", c.note);
    }

    #[test]
    fn a_folder_with_only_one_of_the_two_files_is_not_a_pair() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "sdk", true);
        hashes.remove(&PathBuf::from("sdk").join("dxil.dll"));
        assert!(choose(&Stub { exe: None, sdk: vec!["sdk".into()], hashes }).dxc.is_none());
    }

    /// Nothing usable anywhere: FXC, with the reason in the one line, and no failure.
    #[test]
    fn with_no_verified_pair_the_compiler_is_fxc_and_the_line_says_why() {
        let none = choose(&Stub { exe: Some("exe".into()), sdk: vec![], hashes: HashMap::new() });
        assert!(none.dxc.is_none() && none.note.contains("FXC") && none.note.contains("no Windows SDK"), "{}", none.note);
        let mut hashes = HashMap::new();
        pair(&mut hashes, "sdk", false);
        let bad = choose(&Stub { exe: None, sdk: vec!["sdk".into()], hashes });
        assert!(bad.dxc.is_none() && bad.note.contains("without a DXC pair we measured"), "{}", bad.note);
    }

    /// Shader flags never follow DEBUG (#969): the build's validation stays.
    #[test]
    fn the_instance_flags_never_include_debug() {
        assert!(!instance_flags().contains(wgpu::InstanceFlags::DEBUG));
        assert_eq!(instance_flags() | wgpu::InstanceFlags::DEBUG, wgpu::InstanceFlags::default() | wgpu::InstanceFlags::DEBUG, "nothing else is dropped");
    }

    /// On JW's machine (the SDK is installed): the real choice verifies the SDK's pair. Informational where there is no SDK.
    #[test]
    fn the_real_environment_gives_a_choice_with_a_note() {
        let c = choice();
        eprintln!("DXC choice: {}", c.note);
        assert!(c.note.starts_with("shader compiler: "));
    }
}

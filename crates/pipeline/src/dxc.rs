//! Which shader compiler DX12 uses (#969).
//!
//! wgpu compiles the display pipeline's shaders with FXC unless it is given Microsoft's DXC. Measured on JW's machine: a start-up
//! of 8.5 to 12 s with FXC (optimised) against 0.8 to 1.5 s with DXC, and no visible change in the picture (at most 1/255 on 0.01% of
//! the bytes). So this looks for the two files DXC is made of, `dxcompiler.dll` and `dxil.dll`, in two places and takes the first
//! pair that is trusted:
//!
//! 1. beside the exe (shipped with the app, if that is decided): the SHA-256 of each is one we measured;
//! 2. the installed Windows SDK's `bin\<version>\x64`, found at run time (newest version first), nothing copied from it: each file's
//!    Authenticode signature is valid and its signer's organisation is Microsoft Corporation, and its version is at least 1.8. No hash
//!    pin here, so an SDK update does not silently drop back to FXC. The signature check is OFFLINE (no revocation check, no
//!    network retrieval): it never waits on the network. It runs on the thread that creates the viewport, never the window's.
//!
//! If neither has a trusted pair the compiler is FXC, which works everywhere: never a hard failure. The choice, why, and what the
//! check cost in ms is one line in [`Choice::note`], logged at every launch.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The pair the installer puts beside the exe (#1129): Microsoft.Direct3D.DXC 1.10.2611.19, `dxcompiler.dll` then `dxil.dll`.
/// `tools/dxc/stage.js` holds the same two hashes.
pub const SHIPPED_DXC: (&str, &str) = (
    "518cca724267f5d89e1ab5610b70cdcb29311ed65bb9f20ce956f451e7245238",
    "5f85c590a2580c261c8969d1667b8ffeb9bd4bb4e983e067ec880ae4e7039b85",
);

/// A copy beside the exe is used only if it is one of these pairs: the shipped one, or the SDK 10.0.26100.0 pair measured on JW's
/// machine (#969).
pub const KNOWN_DXC: &[(&str, &str)] = &[
    SHIPPED_DXC,
    ("78b5e21a91707b4a567ef281a519c52a45b709561202f54c5ad79c5a315847ed", "77e039c905030a641e53658a008b74e90635a5ea9b6b79eabd0f2003bdfca59a"),
];

/// Where a pair was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    BesideExe,
    Sdk,
}

/// The compiler chosen: a verified DXC pair, or FXC (`dxc: None`), and the one line saying which and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub dxc: Option<(Source, PathBuf, PathBuf)>,
    pub note: String,
    /// Which compiler it is, for what depends on the exact pixels (the look fingerprint): "dxc-1.10" (the shipped pair), "dxc-sdk", or "fxc".
    pub id: &'static str,
    /// What the checks cost (hashing and signature verification), in ms.
    pub check_ms: f64,
}

/// The oldest DXC we use: file version major, minor.
pub const MIN_DXC_VERSION: (u32, u32) = (1, 8);

/// What [`choose`] looks at, so each step is tested with a stub and no real files.
pub trait Env {
    /// The folder the exe is in.
    fn exe_dir(&self) -> Option<PathBuf>;
    /// The SDK's `x64` bin folders, newest version first (empty with no SDK).
    fn sdk_dirs(&self) -> Vec<PathBuf>;
    /// The lower-case hex SHA-256 of the file, or None when it is absent or unreadable.
    fn sha256(&self, path: &Path) -> Option<String>;
    /// Ok when the file's Authenticode signature is valid, checked offline, and its signer's organisation is Microsoft Corporation;
    /// otherwise why not.
    fn microsoft_signed(&self, path: &Path) -> Result<(), String>;
    /// The file's version (major, minor), or None when it has none.
    fn file_version(&self, path: &Path) -> Option<(u32, u32)>;
}

/// The pair beside the exe when it is one we measured, with its id.
fn verified(env: &dyn Env, dir: &Path) -> Option<(PathBuf, PathBuf, &'static str)> {
    let (c, i) = (dir.join("dxcompiler.dll"), dir.join("dxil.dll"));
    let (hc, hi) = (env.sha256(&c)?, env.sha256(&i)?);
    let pair = KNOWN_DXC.iter().find(|(kc, ki)| *kc == hc && *ki == hi)?;
    Some((c, i, if *pair == SHIPPED_DXC { "dxc-1.10" } else { "dxc-sdk" }))
}

/// The SDK pair is trusted when both files are Microsoft-signed and at least [`MIN_DXC_VERSION`]; the error says which check failed.
fn trusted_sdk(env: &dyn Env, dir: &Path) -> Result<(PathBuf, PathBuf), String> {
    let (c, i) = (dir.join("dxcompiler.dll"), dir.join("dxil.dll"));
    for f in [&c, &i] {
        env.sha256(f).ok_or_else(|| format!("{} is missing", f.display()))?; // present and readable
        env.microsoft_signed(f).map_err(|e| format!("{}: {e}", f.display()))?;
        let v = env.file_version(f).ok_or_else(|| format!("{} has no version", f.display()))?;
        if v < MIN_DXC_VERSION {
            return Err(format!("{} is version {}.{}, older than {}.{}", f.display(), v.0, v.1, MIN_DXC_VERSION.0, MIN_DXC_VERSION.1));
        }
    }
    Ok((c, i))
}

/// The first trusted pair, beside the exe and then in the SDK, else FXC.
pub fn choose(env: &dyn Env) -> Choice {
    let t0 = std::time::Instant::now();
    let mut c = choose_inner(env);
    c.check_ms = t0.elapsed().as_secs_f64() * 1000.0;
    c.note = format!("{} ({}; checked in {:.1} ms)", c.note, flags_note(c.dxc.is_some()), c.check_ms);
    c
}

fn choose_inner(env: &dyn Env) -> Choice {
    let mut skipped = Vec::new();
    if let Some(dir) = env.exe_dir() {
        match verified(env, &dir) {
            Some((c, i, id)) => return Choice { id, note: format!("shader compiler: DXC from beside the exe ({})", dir.display()), dxc: Some((Source::BesideExe, c, i)), check_ms: 0.0 },
            None if env.sha256(&dir.join("dxcompiler.dll")).is_some() => skipped.push("a dxcompiler.dll beside the exe is not a version we measured".to_string()),
            None => skipped.push("no dxcompiler.dll and dxil.dll pair beside the exe".to_string()),
        }
    }
    let sdk = env.sdk_dirs();
    for dir in &sdk {
        match trusted_sdk(env, dir) {
            Ok((c, i)) => return Choice { id: "dxc-sdk", note: format!("shader compiler: DXC from the Windows SDK ({})", dir.display()), dxc: Some((Source::Sdk, c, i)), check_ms: 0.0 },
            Err(why) => skipped.push(why),
        }
    }
    if sdk.is_empty() {
        skipped.push("no Windows SDK found".to_string());
    }
    Choice { dxc: None, id: "fxc", note: format!("shader compiler: FXC (slower start-up): {}", skipped.join("; ")), check_ms: 0.0 }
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
    fn microsoft_signed(&self, path: &Path) -> Result<(), String> {
        win::microsoft_signed(path)
    }
    fn file_version(&self, path: &Path) -> Option<(u32, u32)> {
        win::file_version(path)
    }
}

/// The Windows calls: WinVerifyTrust for the signature (offline) and the version resource.
mod win {
    use std::path::Path;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HANDLE, HWND};
    use windows::Win32::Security::Cryptography::{CertGetNameStringW, CERT_NAME_ATTR_TYPE};
    use windows::Win32::Security::WinTrust::{
        WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2,
        WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};

    fn wide(p: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    /// The signature is valid, checked with no revocation lookup and no network retrieval, and the signer's organisation (the
    /// certificate's O, which is "Microsoft Corporation" on both of the SDK's files though their CNs differ) is Microsoft Corporation.
    pub fn microsoft_signed(path: &Path) -> Result<(), String> {
        let w = wide(path);
        let mut file = WINTRUST_FILE_INFO { cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: PCWSTR(w.as_ptr()), ..Default::default() };
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
            dwStateAction: WTD_STATEACTION_VERIFY,
            // offline: no revocation check, and a missing intermediate is not fetched from the network
            dwProvFlags: WTD_REVOCATION_CHECK_NONE | WTD_CACHE_ONLY_URL_RETRIEVAL,
            ..Default::default()
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        // SAFETY: `data` and `file` are live locals for the calls; the state opened by VERIFY is closed below on every path; the
        // pointers WTHelper* return point into that state and are read before it is closed.
        unsafe {
            let status = WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _);
            let result = if status != 0 {
                Err(format!("signature not valid (0x{status:08x})"))
            } else {
                signer_org(data.hWVTStateData).and_then(|org| if org == "Microsoft Corporation" { Ok(()) } else { Err(format!("signed by {org:?}, not Microsoft Corporation")) })
            };
            data.dwStateAction = WTD_STATEACTION_CLOSE;
            WinVerifyTrust(HWND::default(), &mut action, &mut data as *mut _ as *mut _);
            result
        }
    }

    /// The organisation of the signing (leaf) certificate of the verified state.
    unsafe fn signer_org(state: HANDLE) -> Result<String, String> {
        let prov = WTHelperProvDataFromStateData(state);
        if prov.is_null() {
            return Err("no signature data".into());
        }
        let signer = WTHelperGetProvSignerFromChain(prov, 0, false, 0);
        if signer.is_null() {
            return Err("no signer".into());
        }
        let cert = WTHelperGetProvCertFromChain(signer, 0);
        if cert.is_null() || (*cert).pCert.is_null() {
            return Err("no signing certificate".into());
        }
        let oid = b"2.5.4.10\0"; // organizationName
        let mut buf = [0u16; 256];
        let n = CertGetNameStringW((*cert).pCert, CERT_NAME_ATTR_TYPE, 0, Some(oid.as_ptr() as *const _), Some(&mut buf));
        if n <= 1 {
            return Err("the signer has no organisation".into());
        }
        Ok(String::from_utf16_lossy(&buf[..n as usize - 1]))
    }

    /// (major, minor) of the file's fixed version resource.
    pub fn file_version(path: &Path) -> Option<(u32, u32)> {
        let w = wide(path);
        // SAFETY: the buffer is sized by the size query and outlives the VerQueryValueW result, which points into it.
        unsafe {
            let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), None);
            if size == 0 {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            GetFileVersionInfoW(PCWSTR(w.as_ptr()), None, size, buf.as_mut_ptr() as *mut _).ok()?;
            let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
            let mut len = 0u32;
            let root: Vec<u16> = "\\\0".encode_utf16().collect();
            if !VerQueryValueW(buf.as_ptr() as *const _, PCWSTR(root.as_ptr()), &mut p, &mut len).as_bool() || p.is_null() || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>() {
                return None;
            }
            let info = &*(p as *const VS_FIXEDFILEINFO);
            Some((info.dwFileVersionMS >> 16, info.dwFileVersionMS & 0xffff))
        }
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

/// The instance flags for the compiler chosen. With DXC: the build's usual validation but never `DEBUG`, which makes the compiler emit
/// unoptimised shaders (`-Od`): that alone made a draw about 5x slower in JW's builds (#969). With FXC: exactly what it was before (the
/// default, so a debug build keeps `SKIP_OPTIMIZATION`), because FXC optimising the display pipeline costs 8.5 to 12 s at every launch
/// against 2.6 s unoptimised: the fallback must not be slower than before.
pub fn flags_for(dxc: bool) -> wgpu::InstanceFlags {
    if dxc {
        wgpu::InstanceFlags::default().difference(wgpu::InstanceFlags::DEBUG)
    } else {
        wgpu::InstanceFlags::default()
    }
}

/// The flags every viewport uses: [`flags_for`] the compiler [`choice`] made.
pub fn instance_flags() -> wgpu::InstanceFlags {
    flags_for(choice().dxc.is_some())
}

/// What the shaders are compiled as, for the log line: optimised when the flags carry no `DEBUG` (DXC), else the FXC fallback's own
/// unoptimised setting where the build has it (a release build has no `DEBUG` either way, so FXC there is optimised as it always was).
fn flags_note(dxc: bool) -> &'static str {
    match (dxc, flags_for(dxc).contains(wgpu::InstanceFlags::DEBUG)) {
        (true, _) => "optimised",
        (false, true) => "unoptimised: FXC fallback",
        (false, false) => "FXC, this build's default flags",
    }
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
        /// Files that are Microsoft-signed, and the version of each (default 1.8).
        signed: Vec<PathBuf>,
        versions: HashMap<PathBuf, (u32, u32)>,
    }
    fn stub(exe: Option<&str>, sdk: &[&str], hashes: HashMap<PathBuf, String>) -> Stub {
        let signed = hashes.keys().cloned().collect();
        Stub { exe: exe.map(PathBuf::from), sdk: sdk.iter().map(PathBuf::from).collect(), hashes, signed, versions: HashMap::new() }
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
        fn microsoft_signed(&self, p: &Path) -> Result<(), String> {
            if self.signed.iter().any(|s| s == p) { Ok(()) } else { Err("not signed by Microsoft Corporation".into()) }
        }
        fn file_version(&self, _p: &Path) -> Option<(u32, u32)> {
            Some(self.versions.get(_p).copied().unwrap_or((1, 8)))
        }
    }

    /// A pair of files in `dir`; for the exe's folder the hash is the one we measured (`good`) or another.
    fn pair(h: &mut HashMap<PathBuf, String>, dir: &str, good: bool) {
        let (c, i) = KNOWN_DXC[1]; // the SDK-measured pair
        h.insert(PathBuf::from(dir).join("dxcompiler.dll"), if good { c.into() } else { "00".repeat(32) });
        h.insert(PathBuf::from(dir).join("dxil.dll"), i.into());
    }

    /// #1129: the pair the installer carries is taken beside the exe, and the script that stages it checks the same two hashes.
    #[test]
    fn the_shipped_pair_is_known_and_the_staging_script_pins_the_same_files() {
        let mut hashes = HashMap::new();
        hashes.insert(PathBuf::from("exe").join("dxcompiler.dll"), SHIPPED_DXC.0.to_string());
        hashes.insert(PathBuf::from("exe").join("dxil.dll"), SHIPPED_DXC.1.to_string());
        let c = choose(&stub(Some("exe"), &[], hashes));
        assert_eq!(c.dxc.as_ref().map(|d| d.0), Some(Source::BesideExe), "{}", c.note);
        let script = include_str!("../../../tools/dxc/stage.js");
        for (name, hash) in [("dxcompiler.dll", SHIPPED_DXC.0), ("dxil.dll", SHIPPED_DXC.1)] {
            assert!(script.contains(&format!(r#""{name}": "{hash}""#)), "stage.js does not pin {name}");
        }
    }

    /// #1129: an installed app that lost or changed a DLL says so in its one line, never silently.
    #[test]
    fn with_a_file_missing_beside_the_exe_and_no_sdk_the_line_says_so() {
        let mut hashes = HashMap::new();
        hashes.insert(PathBuf::from("exe").join("dxil.dll"), SHIPPED_DXC.1.to_string()); // dxcompiler.dll is gone
        let c = choose(&stub(Some("exe"), &[], hashes));
        assert!(c.dxc.is_none() && c.note.contains("FXC") && c.note.contains("beside the exe"), "{}", c.note);
    }

    /// #1129: the choice says which compiler it is, so the look fingerprint checks that compiler's rows.
    #[test]
    fn the_choice_names_its_compiler() {
        let mut shipped = HashMap::new();
        shipped.insert(PathBuf::from("exe").join("dxcompiler.dll"), SHIPPED_DXC.0.to_string());
        shipped.insert(PathBuf::from("exe").join("dxil.dll"), SHIPPED_DXC.1.to_string());
        assert_eq!(choose(&stub(Some("exe"), &[], shipped)).id, "dxc-1.10");
        let mut sdk = HashMap::new();
        pair(&mut sdk, "sdk", false);
        assert_eq!(choose(&stub(None, &["sdk"], sdk)).id, "dxc-sdk");
        assert_eq!(choose(&stub(None, &[], HashMap::new())).id, "fxc");
    }

    #[test]
    fn a_pinned_pair_beside_the_exe_is_taken_first() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "exe", true);
        pair(&mut hashes, "sdk", false);
        let c = choose(&stub(Some("exe"), &["sdk"], hashes));
        assert_eq!(c.dxc.as_ref().map(|d| d.0), Some(Source::BesideExe), "{}", c.note);
    }

    /// The SDK pair needs no pin: any version that is Microsoft-signed and at least 1.8 is taken, the newest folder first.
    #[test]
    fn with_none_beside_the_exe_the_newest_trusted_sdk_pair_is_taken_whatever_its_hash() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "sdk_old", false);
        pair(&mut hashes, "sdk_new", false);
        let c = choose(&stub(Some("exe"), &["sdk_new", "sdk_old"], hashes));
        let (src, comp, _) = c.dxc.expect("an SDK pair");
        assert_eq!((src, comp), (Source::Sdk, PathBuf::from("sdk_new").join("dxcompiler.dll")));
    }

    /// A copy beside the exe that is not a pinned version is not loaded; the SDK is tried next.
    #[test]
    fn an_unpinned_dll_beside_the_exe_is_skipped_for_the_sdk() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "exe", false);
        pair(&mut hashes, "sdk", false);
        let mut st = stub(Some("exe"), &["sdk"], hashes);
        st.signed.retain(|p| !p.starts_with("exe")); // the exe's copy is not trusted by signature either way: only the pin counts there
        let c = choose(&st);
        assert_eq!(c.dxc.as_ref().map(|d| d.0), Some(Source::Sdk), "{}", c.note);
    }

    /// A newer SDK that fails the checks is passed over for an older one that passes, and each reason is in the line when none does.
    #[test]
    fn an_unsigned_or_old_sdk_pair_is_skipped_and_the_line_says_why() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "sdk_new", false);
        pair(&mut hashes, "sdk_old", false);
        let mut st = stub(None, &["sdk_new", "sdk_old"], hashes);
        st.signed.retain(|p| !p.starts_with("sdk_new")); // the newest is not signed by Microsoft
        assert_eq!(choose(&st).dxc.expect("the older, signed pair").1, PathBuf::from("sdk_old").join("dxcompiler.dll"));
        st.versions.insert(PathBuf::from("sdk_old").join("dxil.dll"), (1, 7)); // and the older one is too old
        let c = choose(&st);
        assert!(c.dxc.is_none(), "{}", c.note);
        assert!(c.note.contains("not signed by Microsoft") && c.note.contains("older than 1.8"), "{}", c.note);
    }

    #[test]
    fn a_folder_with_only_one_of_the_two_files_is_not_a_pair() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "sdk", false);
        hashes.remove(&PathBuf::from("sdk").join("dxil.dll"));
        let c = choose(&stub(None, &["sdk"], hashes));
        assert!(c.dxc.is_none() && c.note.contains("is missing"), "{}", c.note);
    }

    /// Nothing usable anywhere: FXC, with the reason and the cost of the check in the one line, and no failure.
    #[test]
    fn with_no_trusted_pair_the_compiler_is_fxc_and_the_line_says_why_and_what_it_cost() {
        let none = choose(&stub(Some("exe"), &[], HashMap::new()));
        assert!(none.dxc.is_none() && none.note.contains("FXC") && none.note.contains("no Windows SDK") && none.note.contains(" ms)"), "{}", none.note);
    }

    /// The flags follow the compiler (#969): with DXC no DEBUG (optimised), with the FXC fallback exactly today's flags (so the fallback
    /// is not slower than before), and validation is the same either way.
    #[test]
    fn the_instance_flags_follow_the_chosen_compiler() {
        let default = wgpu::InstanceFlags::default();
        assert!(!flags_for(true).contains(wgpu::InstanceFlags::DEBUG), "DXC: never DEBUG");
        assert_eq!(flags_for(true) | wgpu::InstanceFlags::DEBUG, default | wgpu::InstanceFlags::DEBUG, "DXC: nothing else is dropped");
        assert_eq!(flags_for(false), default, "FXC: exactly today's flags");
        assert_eq!(flags_for(true) & !wgpu::InstanceFlags::DEBUG, flags_for(false) & !wgpu::InstanceFlags::DEBUG, "validation is the same");
    }

    /// The line names the flags: DXC says optimised; FXC says what this build's default gives it.
    #[test]
    fn the_note_names_the_flags() {
        let mut hashes = HashMap::new();
        pair(&mut hashes, "sdk", false);
        assert!(choose(&stub(None, &["sdk"], hashes)).note.contains("(optimised; checked in "));
        let fxc = choose(&stub(None, &[], HashMap::new())).note;
        assert!(fxc.contains("FXC fallback") || fxc.contains("FXC, this build's default flags"), "{fxc}");
    }

    /// On JW's machine (the SDK is installed): the real choice verifies the SDK's pair. Informational where there is no SDK.
    #[test]
    fn the_real_environment_gives_a_choice_with_a_note() {
        let c = choice();
        eprintln!("DXC choice: {}", c.note);
        assert!(c.note.starts_with("shader compiler: "));
        // where the SDK is installed (JW's machine) the real signature and version checks must pass for its newest folder
        if RealEnv.sdk_dirs().iter().any(|d| d.join("dxcompiler.dll").exists() && d.join("dxil.dll").exists()) {
            assert!(c.dxc.is_some(), "an installed SDK pair should pass the signature and version checks: {}", c.note);
        }
    }
}

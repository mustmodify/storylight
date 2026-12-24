//! What the installer needs that no ordinary build makes (#1129), asked by the build script and held by a test. Std only: `build.rs` includes this file.

/// The files `tools/dxc/stage.js` puts in `target/release`, as the build script sees them from the app's crate folder.
pub const STAGED_DXC: [&str; 2] = ["../../target/release/dxcompiler.dll", "../../target/release/dxil.dll"];

/// Why the installer cannot be built, or None. `config` is what Tauri's CLI hands the build script (`TAURI_CONFIG`): the `--config` it was given,
/// which only the `bundle` target gives; an ordinary build has none and needs nothing.
pub fn bundle_cannot_be_built(config: Option<&str>, exists: &dyn Fn(&str) -> bool) -> Option<String> {
    let config = config?;
    let missing: Vec<&str> = STAGED_DXC.iter().copied().filter(|f| config.contains(f) && !exists(f)).collect();
    (!missing.is_empty()).then(|| format!("the installer needs DXC and it is not staged ({}): run `node tools/dxc/stage.js <folder>` first (CONTRIBUTING, Building the installer)", missing.join(", ")))
}

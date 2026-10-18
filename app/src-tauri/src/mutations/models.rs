//! Models (#151 E1): which of the app's models are installed, and the opt-in download of the ones that are not.
//!
//! - [`LIST`] `models.list`: every model with its size, what it is for, whether it is installed, whether it ships
//!   with the app (the segmentation model does; nothing is fetched for it) and the free space on the drive it
//!   would be downloaded to. Reads only.
//! - [`DOWNLOAD`] `models.download.run { id }`: fetch one model as a task (progress in the Tasks panel,
//!   cancellable). Refused for an unknown or bundled model, and when the drive would be left with less than
//!   [`FLOOR_BYTES`] free. Each file is kept only with its exact size and sha256 (`storylight_vision::models`).
//!   The size is in `models.list`, so the screen shows it before it asks.
//!
//! Downloads go to the user's own models folder (`%APPDATA%\Storylight\models`,
//! `storylight_library::subjects::user_models_dir`), which the model lookups search last.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use storylight_vision::models::{self, Model};

use crate::commands::{Ctx, Run};
use crate::tasks;

pub const LIST: &str = "models.list";
pub const DOWNLOAD: &str = "models.download.run";
/// Published when a download finished, for the screen to read the list again.
pub const CHANGED: &str = "models.changed";

/// A download is refused when it would leave the drive with less free than this (the same floor the build
/// leases keep, #633).
pub const FLOOR_BYTES: u64 = 20 * 1024 * 1024 * 1024;

#[cfg(windows)]
mod disk {
    extern "system" {
        pub fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
}

/// Bytes free to this user on the drive holding `path` (its nearest existing folder); None when unreadable
/// (then nothing is refused: a broken check must not stop a download the user asked for).
pub fn free_bytes(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let mut p = PathBuf::from(path);
        while !p.exists() {
            if !p.pop() {
                return None;
            }
        }
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut avail = 0u64;
        let ok = unsafe { disk::GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(avail)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Why a download of `bytes` to a drive with `free` bytes free is refused, if it is.
pub fn refusal(bytes: u64, free: Option<u64>) -> Option<String> {
    let free = free?;
    (free < bytes.saturating_add(FLOOR_BYTES)).then(|| {
        format!(
            "Not downloaded: the drive has {:.1} GB free and this needs {:.0} MB, which would leave it under {} GB free. Free some space first.",
            free as f64 / 1e9,
            bytes as f64 / 1e6,
            FLOOR_BYTES / (1024 * 1024 * 1024)
        )
    })
}

/// Is the model installed in a folder the lookups search?
fn installed(m: &Model) -> bool {
    storylight_library::subjects::model_dirs().iter().any(|d| m.present(d))
}

fn model_json(m: &Model) -> Value {
    json!({
        "id": m.id,
        "what": m.what,
        "bytes": m.total_bytes(),
        "files": m.files.iter().map(|f| f.name).collect::<Vec<_>>(),
        "installed": installed(m),
        // no download source: it ships with the app
        "bundled": !m.downloadable(),
    })
}

pub fn list(_c: &Ctx) -> Result<Run, String> {
    let dir = storylight_library::subjects::user_models_dir();
    Ok(Run::Done(json!({
        "models": models::MODELS.iter().map(model_json).collect::<Vec<_>>(),
        "download_dir": dir.to_string_lossy(),
        "free_bytes": free_bytes(&dir),
        "floor_bytes": FLOOR_BYTES,
    })))
}

pub fn download(c: &Ctx) -> Result<Run, String> {
    let id = c.msg.payload.get("id").and_then(Value::as_str).ok_or("id is required: the model to download (see models_list).")?;
    let m = models::find(id).ok_or_else(|| {
        let known: Vec<&str> = models::MODELS.iter().map(|m| m.id).collect();
        format!("There is no model called \"{id}\". The models are: {}.", known.join(", "))
    })?;
    if !m.downloadable() {
        return Err(format!("{id} ships with the app, so there is nothing to download."));
    }
    if installed(m) {
        return Ok(Run::Done(json!({ "id": id, "already": true })));
    }
    let dir = storylight_library::subjects::user_models_dir();
    if let Some(why) = refusal(m.total_bytes(), free_bytes(&dir)) {
        return Err(why);
    }
    let model: &'static Model = m;
    let total_kb = (model.total_bytes() / 1024).max(1) as usize;
    let spec = tasks::Spec {
        kind: "model-download",
        label: format!("Download the {} model ({:.0} MB)", model.id, model.total_bytes() as f64 / 1e6),
        resource: tasks::Resource::Io,
        class: tasks::Class::Action,
        total: total_kb,
        writes_disk: false,
    };
    let task = tasks::spawn_job_task(spec, move |task| {
        let cancel = storylight_pipeline::CancelFlag::default();
        tasks::register_cancel(task, cancel.clone());
        let r = models::download(model, &dir, &mut |done, _| {
            tasks::progress(task, (done / 1024) as usize);
            !cancel.is_set()
        });
        match r {
            Ok(()) => {
                crate::bus_bridge::publish(CHANGED, json!({ "id": model.id }));
                Ok(dir.to_string_lossy().into_owned())
            }
            Err(e) if e.is::<models::Cancelled>() => Err(storylight_pipeline::Cancelled.into()),
            Err(e) => Err(e),
        }
    });
    Ok(Run::Done(json!({ "id": id, "task": task, "bytes": model.total_bytes() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_is_refused_when_it_would_leave_the_drive_under_the_floor() {
        let gb = 1024u64 * 1024 * 1024;
        assert!(refusal(224_005_088, Some(21 * gb)).is_none(), "21 GB free, 0.2 GB wanted: fine");
        let why = refusal(224_005_088, Some(20 * gb + 100_000_000)).unwrap();
        assert!(why.contains("under 20 GB") && why.contains("224 MB"), "{why}");
        assert!(refusal(1, Some(5 * gb)).is_some());
        assert!(refusal(1, None).is_none(), "a drive that cannot be read is not a reason to refuse");
    }

    #[test]
    fn the_models_list_says_what_is_bundled_and_what_a_download_would_cost() {
        let all: Vec<Value> = models::MODELS.iter().map(model_json).collect();
        let by = |id: &str| all.iter().find(|m| m["id"] == id).unwrap();
        assert_eq!(by("regions")["bundled"], true, "the segmentation model ships with the app");
        assert_eq!(by("subject")["bundled"], false);
        assert_eq!(by("subject")["bytes"], 224_005_088u64, "the size is there to show before asking");
        assert_eq!(by("person")["files"].as_array().unwrap().len(), 3);
    }
}

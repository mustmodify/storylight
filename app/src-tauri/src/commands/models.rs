//! Models (#151 E1): which of the app's models are installed, and the opt-in download of the ones that are not.
//!
//! - [`LIST`] `models.list`: every model with its size, what it is for, whether it is installed, and the free space on the drive it would be downloaded to. Reads only.
//! - [`DOWNLOAD`] `models.download.run { id }`: fetch one model as a task (progress in the Tasks panel,
//!   cancellable). Refused for an unknown model, and when the drive would be left with less than
//!   [`FLOOR_BYTES`] free. Each file is kept only with its exact size and sha256 (`storylight_vision::models`).
//!   The size is in `models.list`, so the screen shows it before it asks.
//!
//! Downloads go to the user's own models folder (`%APPDATA%\Storylight\models`,
//! `storylight_library::subjects::user_models_dir`), which the model lookups search last.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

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

/// Bytes free to this user on the drive holding `path` (its nearest existing folder); None when unreadable
/// (then nothing is refused: a broken check must not stop a download the user asked for). The one reader is shared with the
/// import's free-space check (`storylight_ingest::diskfree`, #424).
pub fn free_bytes(path: &Path) -> Option<u64> {
    storylight_ingest::diskfree::free_bytes(path)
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

/// How a model's download stands, for the screen's card: its running task and the bytes done, or why the last one did not land.
fn download_state(flights: &Flights, id: &str) -> (Option<u64>, u64, Option<String>) {
    let task = flights.task(id);
    let done = task.and_then(|t| tasks::list().iter().find(|x| x.id == t).map(|x| x.done as u64 * 1024)).unwrap_or(0);
    (task, done, flights.failure(id))
}

/// Is the model installed in a folder the lookups search?
fn installed(m: &Model) -> bool {
    storylight_library::subjects::model_dirs().iter().any(|d| m.present(d))
}

fn model_json(m: &Model) -> Value {
    let (task, done, error) = download_state(&FLIGHTS, m.id);
    json!({
        "task": task,
        "done": done,
        "error": error,
        "id": m.id,
        "what": m.what,
        "bytes": m.total_bytes(),
        "files": m.files.iter().map(|f| f.name).collect::<Vec<_>>(),
        "installed": installed(m),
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

/// Something to do once a model has landed.
pub(crate) type Then = Box<dyn FnOnce() + Send>;

/// The downloads under way: one per model, each with its task and what waits for it (#1132). A second request for a model joins the first.
/// Beside them, why each model's last download failed or was refused, for the screen's card (#1169); a new start forgets it.
#[derive(Default)]
pub(crate) struct Flights(Mutex<BTreeMap<&'static str, (u64, Vec<Then>)>>, Mutex<BTreeMap<&'static str, String>>);

impl Flights {
    pub(crate) const fn new() -> Flights {
        Flights(Mutex::new(BTreeMap::new()), Mutex::new(BTreeMap::new()))
    }

    pub(crate) fn task(&self, id: &str) -> Option<u64> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get(id).map(|(task, _)| *task)
    }

    pub(crate) fn fail(&self, id: &'static str, why: String) {
        self.1.lock().unwrap_or_else(|e| e.into_inner()).insert(id, why);
    }

    pub(crate) fn failure(&self, id: &str) -> Option<String> {
        self.1.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
    }

    /// The task fetching `id`, started by `start` if there is none. `start` runs under the lock, so its job cannot land before it is listed.
    pub(crate) fn join(&self, id: &'static str, then: Option<Then>, start: impl FnOnce() -> Result<u64, String>) -> Result<u64, String> {
        let mut flights = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((task, waiting)) = flights.get_mut(id) {
            waiting.extend(then);
            return Ok(*task);
        }
        self.1.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        let task = start().inspect_err(|why| self.fail(id, why.clone()))?;
        flights.insert(id, (task, then.into_iter().collect()));
        Ok(task)
    }

    /// The download of `id` ended. What waited is done when it landed and dropped when it did not: the next request tries again.
    pub(crate) fn ended(&self, id: &str, landed: bool) {
        let waiting = self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        if let Some((_, waiting)) = waiting.filter(|_| landed) {
            waiting.into_iter().for_each(|then| then());
        }
    }
}

static FLIGHTS: Flights = Flights::new();

/// Tells [`FLIGHTS`] how a download ended, however its job ends (a panic included).
struct Ending(&'static str, bool);

impl Drop for Ending {
    fn drop(&mut self) {
        FLIGHTS.ended(self.0, self.1);
        crate::bus_bridge::publish(CHANGED, json!({ "id": self.0 }));
    }
}

/// Start (or join) the download of model `id`, and run `then` when it has landed. Refused when the drive is too full.
pub(crate) fn fetch(id: &str, then: Option<Then>) -> Result<u64, String> {
    let model: &'static Model = models::find(id).ok_or_else(|| format!("There is no model called \"{id}\"."))?;
    let mut started = false;
    let task = FLIGHTS.join(model.id, then, || {
        // a test downloads nothing
        if cfg!(test) {
            return Err(format!("{} is not downloaded in a test", model.id));
        }
        let dir = storylight_library::subjects::user_models_dir();
        if let Some(why) = refusal(model.disk_bytes(), free_bytes(&dir)) {
            return Err(why);
        }
        let spec = tasks::Spec {
            kind: "model-download",
            label: format!("Download the {} model ({:.0} MB)", model.id, model.total_bytes() as f64 / 1e6),
            resource: tasks::Resource::Io,
            class: tasks::Class::Action,
            total: (model.total_bytes() / 1024).max(1) as usize,
            writes_disk: false,
        };
        started = true;
        Ok(tasks::spawn_job_task(spec, move |task| {
            let mut ending = Ending(model.id, false);
            let cancel = storylight_pipeline::CancelFlag::default();
            tasks::register_cancel(task, cancel.clone());
            let r = models::download(model, &dir, &mut |done, _| {
                tasks::progress(task, (done / 1024) as usize);
                !cancel.is_set()
            });
            match r {
                Ok(()) => {
                    ending.1 = true;
                    if model.id == "describe" {
                        // the one-time embedding of every analysed photo starts on its own (#790)
                        crate::resume::backfill_after_download();
                    }
                    Ok(dir.to_string_lossy().into_owned())
                }
                Err(e) if e.is::<models::Cancelled>() => Err(storylight_pipeline::Cancelled.into()),
                Err(e) => {
                    FLIGHTS.fail(model.id, e.to_string());
                    Err(e)
                }
            }
        }))
    });
    // every open screen hears of a download, whoever asked for it (#1169)
    if started || task.is_err() {
        crate::bus_bridge::publish(CHANGED, json!({ "id": model.id }));
    }
    task
}

pub fn download(c: &Ctx) -> Result<Run, String> {
    let id = c.msg.payload.get("id").and_then(Value::as_str).ok_or("id is required: the model to download (see models_list).")?;
    let m = models::find(id).ok_or_else(|| {
        let known: Vec<&str> = models::MODELS.iter().map(|m| m.id).collect();
        format!("There is no model called \"{id}\". The models are: {}.", known.join(", "))
    })?;
    if !m.downloadable() {
        return Err(format!("{id} has no download."));
    }
    if installed(m) {
        return Ok(Run::Done(json!({ "id": id, "already": true })));
    }
    let task = fetch(m.id, None)?;
    Ok(Run::Done(json!({ "id": id, "task": task, "bytes": m.total_bytes() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1132: everything that needs a model while it is on its way joins the one download, and is done when it lands; a failed one is asked again.
    #[test]
    fn one_download_per_model_and_what_waited_runs_when_it_lands() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let (flights, starts, ran) = (Flights::new(), AtomicUsize::new(0), Arc::new(AtomicUsize::new(0)));
        let ask = || {
            let ran = ran.clone();
            flights.join("regions", Some(Box::new(move || { ran.fetch_add(1, Ordering::SeqCst); })), || Ok(starts.fetch_add(1, Ordering::SeqCst) as u64 + 7))
        };
        assert_eq!((ask(), ask(), ask()), (Ok(7), Ok(7), Ok(7)));
        assert_eq!((starts.load(Ordering::SeqCst), ran.load(Ordering::SeqCst)), (1, 0), "one download, nothing done before it lands");
        flights.ended("regions", true);
        assert_eq!(ran.load(Ordering::SeqCst), 3);
        ask().unwrap();
        flights.ended("regions", false);
        assert_eq!((starts.load(Ordering::SeqCst), ran.load(Ordering::SeqCst)), (2, 3), "a failed download does nothing that waited");
        assert!(flights.join("subject", None, || Err("full".into())).is_err());
        assert_eq!(flights.join("subject", None, || Ok(1)), Ok(1), "a refused start is not remembered");
    }

    /// #1169: the card reads how a download stands from the list: its task while it runs, the reason when it did not land, and neither after a new start.
    #[test]
    fn a_download_says_its_task_and_why_it_failed() {
        let flights = Flights::new();
        assert!(flights.join("remove", None, || Err("the drive is full".into())).is_err());
        assert_eq!(download_state(&flights, "remove"), (None, 0, Some("the drive is full".into())), "a refusal is kept");
        flights.join("remove", None, || Ok(9)).unwrap();
        assert_eq!(download_state(&flights, "remove"), (Some(9), 0, None), "a new start forgets it");
        flights.fail("remove", "no network".into());
        flights.ended("remove", false);
        assert_eq!(download_state(&flights, "remove"), (None, 0, Some("no network".into())));
    }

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
    fn the_models_list_says_what_each_download_would_cost() {
        let all: Vec<Value> = models::MODELS.iter().map(model_json).collect();
        let by = |id: &str| all.iter().find(|m| m["id"] == id).unwrap();
        assert_eq!(by("regions")["bytes"], 38_625_002u64, "the region model is a download (#1132)");
        assert!(models::MODELS.iter().all(|m| m.downloadable()), "the installer carries no model, so every one has a source");
        assert_eq!(by("subject")["bytes"], 224_005_088u64, "the size is there to show before asking");
        assert_eq!(by("person")["files"].as_array().unwrap().len(), 3);
        assert_eq!(by("describe")["bytes"], 154_943_787u64);
        assert_eq!(by("describe")["files"].as_array().unwrap().len(), 3);
        assert!(by("describe")["what"].as_str().unwrap().starts_with("Words:"));
    }
}

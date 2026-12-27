//! The region model (#1132, JW: "I don't see why you would need to be installed with the app"): it is not in the installer. The first thing that needs
//! it (Auto Texture, an AI mask by region, Smooth backdrop) starts its download, says so, and is done when the file has landed. Everything that asks
//! meanwhile joins the one download (`commands::models::fetch`).

use std::time::Duration;

use serde_json::{json, Value};
use storylight_bus::Message;

use crate::commands::models::{self, Then};
use crate::commands::{Ctx, Run};

const MODEL: &str = "regions";

/// What a person is told while it is on its way.
pub(crate) fn getting() -> String {
    downloading(&[MODEL])
}

fn size(id: &str) -> u64 {
    storylight_vision::models::find(id).map_or(0, |m| m.total_bytes())
}

fn downloading(ids: &[&str]) -> String {
    format!("Downloading what this needs ({:.0} MB)…", ids.iter().map(|id| size(id)).sum::<u64>() as f64 / 1e6)
}

/// Is it missing here? (`paths` are the photos of the request: a test names its own as missing, without touching the process's model folders.)
pub(crate) fn missing(paths: &[String]) -> bool {
    lacks(paths, MODEL)
}

/// Run `then` once the region model has landed, starting the download if none is under way. `Err` says why it cannot be started; `then` is then dropped.
pub(crate) fn fetch_then(paths: &[String], then: Then) -> Result<(), String> {
    fetch_model(paths, MODEL, Some(then))
}

fn fetch_model(paths: &[String], id: &'static str, then: Option<Then>) -> Result<(), String> {
    #[cfg(test)]
    if pretend::covers(paths) {
        then.into_iter().for_each(pretend::queue);
        return Ok(());
    }
    let _ = paths;
    crate::applog::warn("models", &format!("{id} is not installed: downloading it"));
    models::fetch(id, then).map(|_| ())
}

/// For a request that can only be done with a download (an AI mask, Smooth backdrop): when one of `ids` is missing, the same request is sent again
/// once it lands, and the answer now says so, naming each and its size (#1169). `None`: everything is here, carry on.
pub(crate) fn defer_for(c: &Ctx, paths: &[String], ids: &[&'static str]) -> Option<Result<Run, String>> {
    let need: Vec<&'static str> = ids.iter().copied().filter(|id| lacks(paths, id)).collect();
    let first = *need.first()?;
    let (topic, payload): (String, Value) = (c.msg.topic.clone(), c.msg.payload.clone());
    let again: Then = Box::new(move || {
        if let Err(e) = storylight_bus::bus().call(Message::backend(&topic, payload), Duration::from_secs(60)) {
            crate::applog::warn("models", &format!("{topic} after its download landed: {e}"));
        }
    });
    // the request is sent once, when the first lands; if another is still on its way then, it waits for that one
    let started = fetch_model(paths, first, Some(again)).and_then(|()| need[1..].iter().try_for_each(|id| fetch_model(paths, id, None)));
    Some(started.map(|()| {
        let needs: Vec<Value> = need.iter().map(|id| json!({ "id": id, "bytes": size(id) })).collect();
        Run::Done(json!({ "getting": downloading(&need), "needs": needs }))
    }))
}

/// [`defer_for`] the region model alone.
pub(crate) fn defer(c: &Ctx, paths: &[String]) -> Option<Result<Run, String>> {
    defer_for(c, paths, &[MODEL])
}

fn lacks(paths: &[String], id: &str) -> bool {
    #[cfg(test)]
    if pretend::covers(paths) {
        return true;
    }
    let _ = paths;
    storylight_library::ai_mask::availability(if id == MODEL { "plants" } else { id }).is_err()
}

/// Test only: photos under `prefix` behave as on a computer without the model, and what waits for it is held here instead of downloading anything.
#[cfg(test)]
pub(crate) mod pretend {
    use super::Then;
    use std::sync::{Mutex, MutexGuard};

    static STATE: Mutex<Option<(String, Vec<Then>)>> = Mutex::new(None);
    static TURN: Mutex<()> = Mutex::new(());

    fn state() -> MutexGuard<'static, Option<(String, Vec<Then>)>> {
        STATE.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) struct Missing(#[allow(dead_code)] MutexGuard<'static, ()>);
    impl Drop for Missing {
        fn drop(&mut self) {
            *state() = None;
        }
    }
    pub(crate) fn missing_under(prefix: &str) -> Missing {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        *state() = Some((prefix.to_string(), Vec::new()));
        Missing(turn)
    }
    pub(crate) fn covers(paths: &[String]) -> bool {
        state().as_ref().is_some_and(|(p, _)| !paths.is_empty() && paths.iter().all(|x| x.starts_with(p.as_str())))
    }
    pub(crate) fn queue(then: Then) {
        if let Some((_, held)) = state().as_mut() {
            held.push(then);
        }
    }
    pub(crate) fn waiting() -> usize {
        state().as_ref().map_or(0, |(_, held)| held.len())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};
    use storylight_bus::Message;

    /// #1169: the press is the yes. A subject mask asked for without its download is queued behind it, not refused, and the answer names what is being downloaded and its size.
    #[test]
    fn a_subject_mask_without_its_download_waits_for_it() {
        let d = std::env::temp_dir().join(format!("sl-subject1169-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0);
        let path = "c:/region1132/a.cr3".to_string();
        cat.photo_add(&[(path.clone(), 1)]).unwrap();
        let _missing = super::pretend::missing_under("c:/region1132/");
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = crate::commands::init_on(bus, cat.clone());
        let reply: Value = bus.call(Message::backend("develop.mask.add", json!({ "path": path, "group": "subject" })), std::time::Duration::from_secs(30)).unwrap();
        assert_eq!(reply["needs"], json!([{ "id": "subject", "bytes": 224_005_088u64 }]), "{reply}");
        assert_eq!(reply["getting"], json!("Downloading what this needs (224 MB)…"), "{reply}");
        assert_eq!(super::pretend::waiting(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}

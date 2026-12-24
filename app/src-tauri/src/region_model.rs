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
    let bytes = storylight_vision::models::find(MODEL).map_or(0, |m| m.total_bytes());
    format!("Getting the region model ({:.0} MB)…", bytes as f64 / 1e6)
}

/// Is it missing here? (`paths` are the photos of the request: a test names its own as missing, without touching the process's model folders.)
pub(crate) fn missing(paths: &[String]) -> bool {
    #[cfg(test)]
    if pretend::covers(paths) {
        return true;
    }
    let _ = paths;
    storylight_library::ai_mask::availability("plants").is_err()
}

/// Run `then` once the model has landed, starting the download if none is under way. `Err` says why it cannot be started; `then` is then dropped.
pub(crate) fn fetch_then(paths: &[String], then: Then) -> Result<(), String> {
    #[cfg(test)]
    if pretend::covers(paths) {
        pretend::queue(then);
        return Ok(());
    }
    let _ = paths;
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| crate::applog::warn("models", "the region model is not installed: downloading it"));
    models::fetch(MODEL, Some(then)).map(|_| ())
}

/// For a request that can only be done with the model (an AI mask by region, Smooth backdrop): when it is missing, the same request is sent again
/// once it lands, and the answer now says so. `None`: the model is here, carry on.
pub(crate) fn defer(c: &Ctx, paths: &[String]) -> Option<Result<Run, String>> {
    if !missing(paths) {
        return None;
    }
    let (topic, payload): (String, Value) = (c.msg.topic.clone(), c.msg.payload.clone());
    let again: Then = Box::new(move || {
        if let Err(e) = storylight_bus::bus().call(Message::backend(&topic, payload), Duration::from_secs(60)) {
            crate::applog::warn("models", &format!("{topic} after the region model landed: {e}"));
        }
    });
    Some(fetch_then(paths, again).map(|()| Run::Done(json!({ "getting": getting() }))))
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

//! The Art filters screen's squares (#1144): each is the open photo under one filter, drawn by Develop's own engine, one short
//! job on the render thread at a time, so a slider or a resize is served between two squares.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use base64::Engine;
use storylight_pipeline::CancelFlag;
use tauri::{Emitter, Manager};

use crate::art_filters::ArtFilterEdit;
use crate::render::TilePixels;
use crate::DevelopEdit;

/// One square to draw: the key the page knows it by, and the filter (`None` = No filter).
#[derive(serde::Deserialize, Clone)]
pub(crate) struct Want {
    pub key: String,
    pub id: Option<String>,
    #[serde(default = "full")]
    pub strength: f32,
}

fn full() -> f32 {
    100.0
}

/// What a run did, for its log line.
#[derive(Default, Debug)]
pub(crate) struct Stats {
    pub draws: usize,
    pub first_ms: Option<f64>,
    pub all_ms: f64,
}

/// The photo's edit with the filter a square wants in place of the one it has.
pub(crate) fn edit_for(edit: &DevelopEdit, want: &Want) -> DevelopEdit {
    let mut out = edit.clone();
    out.art_filter = want.id.clone().filter(|_| want.strength > 0.0).map(|id| ArtFilterEdit { id, strength: want.strength.min(100.0) });
    out
}

/// Draw the squares one after another, handing each to `emit` as it is made. Stops between two squares once `cancel` is set,
/// and at the first one that cannot be drawn (the photo changed, or the GPU failed).
pub(crate) async fn run<D, F>(edit: &DevelopEdit, wanted: &[Want], cancel: &CancelFlag, mut draw: D, emit: &mut (dyn FnMut(&str, TilePixels) + Send)) -> (Stats, Result<(), String>)
where
    D: FnMut(DevelopEdit) -> F,
    F: std::future::Future<Output = Result<TilePixels, String>>,
{
    let started = Instant::now();
    let ms = || started.elapsed().as_secs_f64() * 1000.0;
    let mut stats = Stats::default();
    let mut end = Ok(());
    for want in wanted {
        if cancel.is_set() {
            break;
        }
        match draw(edit_for(edit, want)).await {
            Ok(tile) => {
                stats.draws += 1;
                if cancel.is_set() {
                    break;
                }
                emit(&want.key, tile);
                stats.first_ms.get_or_insert_with(ms);
            }
            Err(e) => {
                end = Err(e);
                break;
            }
        }
    }
    stats.all_ms = ms();
    (stats, end)
}

/// The runs that can still be stopped: id -> its cancel flag.
static RUNS: Mutex<Vec<(u64, CancelFlag)>> = Mutex::new(Vec::new());

pub(crate) fn jpeg_url(tile: TilePixels) -> Option<String> {
    let img = image::RgbImage::from_raw(tile.w, tile.h, tile.rgb)?;
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 82).encode_image(&img).ok()?;
    Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)))
}

/// Draw the squares of the photo Develop shows, under `edit` (the sliders as they are now). Each is sent as the event
/// `artfilter://preview` `{ id, key, src }`, then `artfilter://preview-done` `{ id, complete }`. Returns the run's id.
#[tauri::command]
pub(crate) async fn art_filter_previews_start(app: tauri::AppHandle, path: String, edit: DevelopEdit, wanted: Vec<Want>, long_edge: u32) -> Result<u64, String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if !crate::work::develop_shows(&path) {
        return Err("Develop is not showing this photo".into());
    }
    // another open from here on refuses the rest of the squares
    let gen = crate::OPEN_GEN.load(Ordering::SeqCst);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let cancel = CancelFlag::default();
    RUNS.lock().map_err(|e| e.to_string())?.push((id, cancel.clone()));
    let long_edge = long_edge.clamp(64, 2048);
    tauri::async_runtime::spawn(async move {
        let draw = |edit: DevelopEdit| {
            let app = app.clone();
            async move {
                let (reply, rx) = tokio::sync::oneshot::channel();
                app.state::<crate::AppState>().render.send(crate::render::Msg::FilterTile { gen, edit: Box::new(edit), long_edge, reply });
                crate::render::await_reply("art filter square", rx).await
            }
        };
        let mut emit = |key: &str, tile: TilePixels| {
            if let Some(src) = jpeg_url(tile) {
                let _ = app.emit("artfilter://preview", serde_json::json!({ "id": id, "key": key, "src": src }));
            }
        };
        let (stats, end) = run(&edit, &wanted, &cancel, draw, &mut emit).await;
        if let Ok(mut v) = RUNS.lock() {
            v.retain(|(i, _)| *i != id);
        }
        // the one line a run leaves (#1144): the budgets are first square 500 ms, all of them 2 s
        crate::applog::proc(
            &format!(
                "art filter squares on Develop's engine at {long_edge} px: {} of {} draws, first {} ms, all {:.0} ms{}",
                stats.draws,
                wanted.len(),
                stats.first_ms.map_or("-".to_string(), |f| format!("{f:.0}")),
                stats.all_ms,
                match &end {
                    Err(e) => format!(", stopped: {e}"),
                    Ok(()) if cancel.is_set() => ", closed".to_string(),
                    Ok(()) => String::new(),
                }
            ),
        );
        let _ = app.emit("artfilter://preview-done", serde_json::json!({ "id": id, "complete": end.is_ok() && !cancel.is_set() }));
    });
    Ok(id)
}

/// Stop a run of [`art_filter_previews_start`] (the screen was closed). Nothing if it has ended.
#[tauri::command]
pub(crate) async fn art_filter_previews_stop(id: u64) -> Result<(), String> {
    if let Ok(v) = RUNS.lock() {
        if let Some((_, c)) = v.iter().find(|(i, _)| *i == id) {
            c.set();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wants(ids: &[Option<&str>]) -> Vec<Want> {
        ids.iter().enumerate().map(|(i, id)| Want { key: format!("k{i}"), id: id.map(str::to_string), strength: 100.0 }).collect()
    }
    fn tile() -> TilePixels {
        TilePixels { rgb: vec![0; 3], w: 1, h: 1 }
    }
    fn filter_of(e: &DevelopEdit) -> String {
        serde_json::to_value(e).unwrap()["art_filter"]["id"].as_str().unwrap_or("none").to_string()
    }
    fn go(wanted: &[Want], cancel_after: usize, fail_at: usize) -> (Vec<String>, Vec<String>, Stats, Result<(), String>) {
        let own: DevelopEdit = serde_json::from_value(json!({ "exposure": 0.5, "art_filter": { "id": "noir", "strength": 100 } })).unwrap();
        let cancel = CancelFlag::default();
        let (mut drawn, mut sent) = (Vec::new(), Vec::new());
        let (stats, end) = tauri::async_runtime::block_on(run(
            &own,
            wanted,
            &cancel,
            |e| {
                assert_eq!(e.exposure, 0.5, "the photo's own sliders are in every square");
                drawn.push(filter_of(&e));
                if drawn.len() == cancel_after {
                    cancel.set();
                }
                std::future::ready(if drawn.len() == fail_at { Err("gone".to_string()) } else { Ok(tile()) })
            },
            &mut |key, _| sent.push(key.to_string()),
        ));
        (drawn, sent, stats, end)
    }

    #[test]
    fn a_run_draws_each_square_once_under_its_own_filter() {
        let (drawn, sent, stats, end) = go(&wants(&[None, Some("honey"), Some("icy")]), 0, 0);
        assert_eq!(drawn, ["none", "honey", "icy"]);
        assert_eq!(sent, ["k0", "k1", "k2"]);
        assert!(end.is_ok() && stats.draws == 3 && stats.first_ms.is_some_and(|f| f <= stats.all_ms), "{stats:?}");
    }

    #[test]
    fn closing_stops_the_run_between_two_squares_and_so_does_a_failed_draw() {
        let all = wants(&[None, Some("honey"), Some("icy"), Some("noir")]);
        let (drawn, sent, ..) = go(&all, 2, 0);
        assert_eq!((drawn.len(), sent.len()), (2, 1), "the square in hand when the screen closed is not sent");
        let (drawn, sent, _, end) = go(&all, 0, 2);
        assert_eq!((drawn.len(), sent.len(), end), (2, 1, Err("gone".to_string())));
    }
}

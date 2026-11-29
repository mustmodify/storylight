//! The render fill (#645, #605 step 3): a background chore that draws every photo of the open
//! collection that has no render of its photo as it is now, so every tile can be Storylight's own
//! picture instead of the camera's JPEG. The open stack's frames go first, then the stacks on
//! screen in tile order, then the rest in shooting order (`work::render_rank`, the same places the
//! per-photo work queue uses), and it follows the screen: a stack opened a moment ago moves to the
//! front. It draws one photo at a time on its own low-priority thread (each draw takes the GPU
//! engine and a decode), waits behind the thumbnail decodes for the GpuDecode permit, and stops
//! while the machine is at red. When a photo's render lands the UI hears `rendered/ready`.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use storylight_catalog::Catalog;
use storylight_library::work::Lane;
use storylight_metrics::place::{gate, Bands, Class, Gate, Kind, Place, Screen, Weights, World};
use storylight_metrics::Band;

use crate::{rendered, tasks, work};

/// One photo waiting to be drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    photo: String,
    collection: String,
    /// Its place in the collection's shooting order.
    order: u64,
    /// An edit just settled on it: draw it before anything else.
    urgent: bool,
    /// When it was queued, so the log can say how long an edit's picture took (#699).
    queued: Instant,
}

#[derive(Default)]
struct State {
    todo: Vec<Item>,
    /// The Tasks panel entry, while there is work.
    task: Option<tasks::Active>,
    total: usize,
    done: usize,
    started: Option<Instant>,
    worker: bool,
}

static FILL: OnceLock<(Mutex<State>, Condvar)> = OnceLock::new();

fn fill() -> &'static (Mutex<State>, Condvar) {
    FILL.get_or_init(|| (Mutex::new(State::default()), Condvar::new()))
}

fn lock() -> MutexGuard<'static, State> {
    fill().0.lock().unwrap_or_else(|e| e.into_inner())
}

/// The item to draw next: the best place by `rank` (lower is better), the first queued on a tie.
fn best(items: &[Item], rank: &dyn Fn(&Item) -> (Lane, u64)) -> Option<usize> {
    items
        .iter()
        .enumerate()
        .min_by_key(|(i, it)| {
            let (lane, order) = if it.urgent { (Lane::Action, 0) } else { rank(it) };
            (lane, order, *i)
        })
        .map(|(i, _)| i)
}

/// Queue the photos of `collection` (in shooting order) that have no current render; a photo
/// already waiting keeps its place. Returns how many were queued.
pub fn start(cat: &Arc<Catalog>, collection: &str, paths: &[String]) -> usize {
    let missing: Vec<(usize, &String)> = paths.iter().enumerate().filter(|(_, p)| !rendered::has_current(cat, p)).collect();
    let n = missing.len();
    if n == 0 {
        return 0;
    }
    {
        let mut s = lock();
        let waiting: std::collections::HashSet<String> = s.todo.iter().map(|i| i.photo.clone()).collect();
        let mut added = 0;
        for (order, p) in missing {
            if waiting.contains(p) {
                continue;
            }
            s.todo.push(Item { photo: p.clone(), collection: collection.to_string(), order: order as u64, urgent: false, queued: Instant::now() });
            added += 1;
        }
        if added > 0 {
            if s.task.is_none() {
                s.task = Some(tasks::Active::start(&tasks::Spec {
                    kind: "render",
                    label: format!("Draw pictures for {}", crate::applog::base(collection)),
                    resource: tasks::Resource::GpuDecode,
                    class: tasks::Class::Chore,
                    total: 0,
                    writes_disk: true,
                }));
                s.total = 0;
                s.done = 0;
                s.started = Some(Instant::now());
            }
            s.total += added;
        }
    }
    ensure_worker(cat.clone());
    fill().1.notify_all();
    n
}

/// An edit settled on these photos: draw them now (their old render stays on the tile until it
/// lands).
pub fn refresh(cat: &Arc<Catalog>, paths: &[String]) {
    {
        let mut s = lock();
        for p in paths {
            match s.todo.iter_mut().find(|i| i.photo == *p) {
                Some(it) => {
                    it.urgent = true;
                    it.queued = Instant::now();
                }
                None => {
                    s.todo.push(Item { photo: p.clone(), collection: String::new(), order: 0, urgent: true, queued: Instant::now() });
                    s.total += 1;
                }
            }
        }
        if s.task.is_none() && !s.todo.is_empty() {
            s.task = Some(tasks::Active::start(&tasks::Spec {
                kind: "render",
                label: "Draw pictures".to_string(),
                resource: tasks::Resource::GpuDecode,
                class: tasks::Class::Chore,
                total: 0,
                writes_disk: true,
            }));
            s.total = s.todo.len();
            s.done = 0;
            s.started = Some(Instant::now());
        }
    }
    ensure_worker(cat.clone());
    fill().1.notify_all();
}

fn ensure_worker(cat: Arc<Catalog>) {
    let mut s = lock();
    if s.worker {
        return;
    }
    s.worker = true;
    drop(s);
    let _ = crate::spawn::spawn_named("render-fill", crate::spawn::Kind::Worker, crate::spawn::Prio::Lower, move || {
        worker(cat);
    });
}

/// Whether the drawing worker waits before the next picture: at red the machine has no room for a chore, a nearly-full disk has no room for
/// the cache it writes (#382), and in Develop the decoder and the GPU are the photo being edited's, except for a photo whose edit just settled.
fn hold_fill(band: Band, disk_full: bool, in_develop: bool, edited: bool) -> bool {
    band == Band::Red || disk_full || (in_develop && !edited)
}

/// The fill as the gates see it (#986 A3-4): a HEAVY draw on the processor and the graphics card that waits while JW is in Develop. One table
/// entry, so #1002's numbers move it with one line (#980: render-fill HEAVY).
pub const FILL_KIND: Kind = Kind {
    weights: Weights { cpu: Some(Class::Heavy), gpu: Some(Class::Heavy), memory: None, disk: None },
    holds_for_develop: true,
};

/// [`hold_fill`] by the place function (`STORYLIGHT_RANKED_WORK`): whether the picture of a photo in `place` waits now. The gate table decides
/// (§11.4, rules for now): in place 1 (the photo in front, or one JW is waiting on) a HEAVY draw runs at red, one at a time (this worker draws
/// one); in place 2 it waits at red (a tile's camera picture shows meanwhile: every place-2 draw is taken as merely in view, the open stack's
/// too, as today); behind that it waits at red. Develop holds it except for a photo whose edit just settled, and a nearly full disk always does
/// (it writes the cache, #382).
fn hold_fill_for(place: Place, band: Band, disk_full: bool, in_develop: bool, edited: bool) -> bool {
    if disk_full {
        return true;
    }
    let world = World { bands: Bands { cpu: band, ..Bands::default() }, develop_up: in_develop && !edited, ..World::default() };
    gate(place, Screen::Visible, &FILL_KIND, &world) != Gate::Run
}

fn worker(cat: Arc<Catalog>) {
    loop {
        let item = {
            let mut s = lock();
            loop {
                if s.todo.is_empty() {
                    if let Some(active) = s.task.take() {
                        let ms = s.started.map_or(0, |t| t.elapsed().as_millis());
                        active.finish(&format!("{} drawn in {:.0} s", s.done, ms as f64 / 1000.0));
                    }
                    s = fill().1.wait(s).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                // At red the machine has no room for a chore, and in Develop the decoder and the
                // GPU are the photo being edited's: wait, and look again. A photo whose edit just settled is
                // the exception (#699): its tile is stale while the user is looking at the edit, so it is
                // drawn now, at the fill's low thread priority, not parked until Develop closes.
                let edited = s.todo.iter().any(|i| i.urgent);
                let (band, disk_full, in_develop) = (tasks::band_for(tasks::Resource::IndexCpu), tasks::disk_full(), work::user_in_develop());
                let i = best(&s.todo, &|it| work::render_rank(&it.photo, &it.collection, it.order)).unwrap_or(0);
                let held = if work::ranked_work_on() {
                    // the best photo's place and the gate table decide (#986 A3-4); the photo is chosen first, so a photo JW waits on is drawn at red
                    let it = &s.todo[i];
                    hold_fill_for(work::fill_place(&it.photo, &it.collection), band, disk_full, in_develop, edited)
                } else {
                    hold_fill(band, disk_full, in_develop, edited)
                };
                if held {
                    s = fill().1.wait_timeout(s, Duration::from_millis(1500)).unwrap_or_else(|e| e.into_inner()).0;
                    continue;
                }
                break s.todo.remove(i);
            }
        };
        // Behind the thumbnail decodes and the like for the GPU, and the health trickle at orange.
        let raised = storylight_threads::normal_while_held(); // normal from before it asks for the GPU permit to after it lets go (#1005)
        let permit = tauri::async_runtime::block_on(tasks::acquire_as(tasks::Resource::GpuDecode, "fill", Some(&item.photo)));
        if !item.urgent {
            tasks::trickle_for_item(tasks::Resource::GpuDecode);
        }
        let drawing = Instant::now();
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rendered::render(&cat, &item.photo, rendered::LONG_EDGE)));
        drop(permit);
        drop(raised);
        if item.urgent {
            // How long an edited photo's tile waited, and for what (#699): the log is where this gets measured.
            let (total, drew) = (item.queued.elapsed().as_millis(), drawing.elapsed().as_millis());
            crate::applog::proc(&format!("render-fill: edited {} drawn {total} ms after it settled ({} ms waiting for Develop or the GPU, {drew} ms drawing)", crate::applog::base(&item.photo), total.saturating_sub(drew)));
        }
        let ok = matches!(made, Ok(Ok(_)));
        if !ok {
            if let Ok(Err(why)) = &made {
                crate::applog::warn("render-fill", &format!("{}: {why}", crate::applog::base(&item.photo)));
            }
        }
        {
            let mut s = lock();
            s.done += 1;
            if let Some(active) = s.task.as_ref() {
                tasks::progress(active.id(), s.done);
            }
        }
        if ok {
            crate::bus_bridge::publish("rendered/ready", serde_json::json!({ "path": item.photo }));
        }
    }
}

/// Queue a collection's missing renders (the UI calls this once the collection's stacks are in).
/// `paths` are in shooting order. Returns how many photos had no current render.
#[tauri::command(async)]
pub fn rendered_fill_start(cat: tauri::State<'_, crate::CatalogState>, collection: String, paths: Vec<String>) -> usize {
    start(&cat.0, &collection, &paths)
}

/// Which of these photos have a render of their photo as it is now (the others are still the
/// camera's picture on screen).
#[tauri::command(async)]
pub fn rendered_have(cat: tauri::State<'_, crate::CatalogState>, paths: Vec<String>) -> Vec<String> {
    paths.into_iter().filter(|p| rendered::has_current(&cat.0, p)).collect()
}

/// An edit settled on the photo Develop is showing (#699): read its tile off Develop's own viewport (one small fit
/// draw and readback, no decode) and keep it as the photo's thumbnail, so its tiles update at once. Answers whether it
/// did: false when Develop is not on this photo (the render fill draws it instead).
#[tauri::command]
pub async fn rendered_tile_from_develop(app: tauri::AppHandle, path: String) -> Result<bool, String> {
    use tauri::Manager;
    if !work::develop_shows(&path) {
        return Ok(false);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.state::<crate::AppState>().render.send(crate::render::Msg::Tile { long_edge: 320, reply: tx });
    let tile = crate::render::await_reply("tile", rx).await?;
    let cat = app.state::<crate::CatalogState>().0.clone();
    let p = path.clone();
    tauri::async_runtime::spawn_blocking(move || rendered::put_develop_tile(&cat, &p, &tile)).await.map_err(|e| e.to_string())??;
    crate::bus_bridge::publish("rendered/ready", serde_json::json!({ "path": path }));
    Ok(true)
}

/// A still of the photo Develop shows, as a JPEG data URL (#718): while a panel is over Develop's native photo window
/// the photo steps aside and the page shows this in its place. One fit draw and readback on the render thread, at about
/// the viewport's size (`long_edge`); no decode.
#[tauri::command]
pub async fn develop_still(app: tauri::AppHandle, long_edge: u32) -> Result<String, String> {
    use tauri::Manager;
    let t = std::time::Instant::now();
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.state::<crate::AppState>().render.send(crate::render::Msg::Tile { long_edge: long_edge.clamp(64, 4096), reply: tx });
    let tile = crate::render::await_reply("tile", rx).await?;
    let url = tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        let img = image::RgbImage::from_raw(tile.w, tile.h, tile.rgb).ok_or("the still is not a whole picture")?;
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&img).map_err(|e| e.to_string())?;
        use base64::Engine;
        Ok(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)))
    })
    .await
    .map_err(|e| e.to_string())??;
    crate::applog::perf("develop still (a fit draw and readback, then a JPEG)", t.elapsed().as_secs_f64() * 1000.0, 50.0);
    Ok(url)
}

/// An edit settled on these photos (Develop saved): draw them again now.
#[tauri::command(async)]
pub fn rendered_refresh(cat: tauri::State<'_, crate::CatalogState>, paths: Vec<String>) {
    refresh(&cat.0, &paths);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #382: a nearly-full disk holds the drawing worker like red does (it writes the picture cache), including a just-edited photo; a disk
    /// with room, a green machine and no Develop do not.
    #[test]
    fn drawing_waits_on_a_full_disk_as_it_does_at_red() {
        assert!(!hold_fill(Band::Green, false, false, false));
        assert!(hold_fill(Band::Green, true, false, false), "a full disk holds it with the processor green");
        assert!(hold_fill(Band::Green, true, true, true), "even a photo whose edit just settled: the cache cannot be written");
        assert!(hold_fill(Band::Red, false, false, false), "red still does");
        assert!(hold_fill(Band::Green, false, true, false), "Develop still does");
        assert!(!hold_fill(Band::Green, false, true, true), "and the edited photo is still the exception to Develop");
    }

    /// #986 A3-4: by the place function, a draw in place 1 runs at red (§11.4) and every other place waits there; Develop and a full disk hold
    /// as they do today; off the switch nothing here is read.
    #[test]
    fn the_fill_by_place_follows_the_gate_table() {
        use Place::*;
        for place in [Now, OnScreen, Next, AssistantCall, ThisCollection, Elsewhere, Upkeep] {
            assert!(!hold_fill_for(place, Band::Green, false, false, false), "{place:?}: at green it draws");
            assert!(!hold_fill_for(place, Band::Orange, false, false, false), "{place:?}: orange only trickles, as today");
        }
        assert!(!hold_fill_for(Now, Band::Red, false, false, false), "place 1 HEAVY runs at red, one at a time (§11.4)");
        for place in [OnScreen, Next, AssistantCall, ThisCollection, Elsewhere, Upkeep] {
            assert!(hold_fill_for(place, Band::Red, false, false, false), "{place:?}: waits at red, as today");
        }
        assert!(hold_fill_for(Now, Band::Green, true, false, false), "a full disk holds it in every place");
        assert!(hold_fill_for(OnScreen, Band::Green, true, true, true), "even an edited photo: the cache cannot be written");
        assert!(hold_fill_for(OnScreen, Band::Green, false, true, false), "Develop holds it");
        assert!(hold_fill_for(Now, Band::Green, false, true, false), "even the photo in front: the editor's GPU is its own");
        assert!(!hold_fill_for(Now, Band::Green, false, true, true), "except the photo whose edit just settled");
    }

    fn item(photo: &str, order: u64) -> Item {
        Item { photo: photo.into(), collection: "c".into(), order, urgent: false, queued: Instant::now() }
    }

    #[test]
    fn the_open_stack_then_the_screen_then_the_rest_in_shooting_order() {
        let items = vec![item("rest2", 2), item("rest1", 1), item("screen9", 9), item("screen3", 3), item("open", 7)];
        let rank = |it: &Item| match it.photo.as_str() {
            "open" => (Lane::Open, it.order),
            "screen9" => (Lane::Visible, 1),
            "screen3" => (Lane::Visible, 0),
            _ => (Lane::Collection, it.order),
        };
        let mut left = items;
        let mut order = Vec::new();
        while let Some(i) = best(&left, &rank) {
            order.push(left.remove(i).photo);
        }
        assert_eq!(order, ["open", "screen3", "screen9", "rest1", "rest2"], "open stack, stacks on screen in tile order, then shooting order");
    }

    #[test]
    fn an_edited_photo_goes_before_everything_and_a_tie_keeps_the_queue_order() {
        let mut edited = item("edited", 99);
        edited.urgent = true;
        let items = vec![item("a", 5), item("b", 5), edited];
        let rank = |it: &Item| (Lane::Open, it.order);
        assert_eq!(best(&items, &rank), Some(2), "an edit that just settled is drawn first, even before the open stack");
        let items = vec![item("a", 5), item("b", 5)];
        assert_eq!(best(&items, &rank), Some(0), "equal places: the one queued first");
        assert_eq!(best(&[], &rank), None);
    }

    /// #1005: the thread that blocks on a GPU permit runs at normal while it holds it (`normal_while_held` before the acquire, dropped after the permit).
    #[test]
    fn the_render_fill_thread_is_normal_while_it_holds_the_gpu_permit() {
        let src = include_str!("fill.rs").replace("\r\n", "\n");
        let at = src.find("normal_while_held()").expect("the holder is raised");
        let acquire = src.find("acquire_as(").expect("takes a permit");
        assert!(at < acquire, "raised before it asks for the permit, so a lowest thread is never switched out right after getting it");
        let tail = &src[acquire..];
        assert!(tail.find("drop(permit)").unwrap() < tail.find("drop(raised)").unwrap(), "the permit goes first, then the thread is lowered");
    }
}

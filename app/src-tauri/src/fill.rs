//! The render fill (#645, #605 step 3): a background chore that draws every photo of the open
//! collection that has no render of its photo as it is now, so every tile can be Storylight's own
//! picture instead of the camera's JPEG. The open stack's frames go first, then the stacks on
//! screen in tile order, then the rest in shooting order (`work::render_rank`, the same places the
//! per-photo work queue uses), and it follows the screen: a stack opened a moment ago moves to the
//! front. It draws one photo at a time on its own low-priority thread (each draw takes the GPU
//! engine and a decode), waits behind the thumbnail decodes for the GpuDecode permit, and stops
//! while the machine is at red. When a photo's render lands the UI hears `rendered/ready`.
//! A draw that never comes back (a graphics driver that stopped answering) is given up on (#1165).

use std::sync::mpsc::RecvTimeoutError;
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
    /// How many of this task's photos were given up on (#1165).
    late: usize,
}

/// How long a draw may take: a WARN at `warn`, given up at `give_up` (#1165).
#[derive(Clone, Copy)]
struct Limits {
    warn: Duration,
    give_up: Duration,
}

/// The driver's own wait for the graphics card ends at 60 s with an error, so a draw still out at 90 s is not coming.
const DRAW_LIMITS: Limits = Limits { warn: crate::draw_watch::WARN_AFTER, give_up: Duration::from_secs(90) };

/// After this many draws given up on (each leaves a thread and its graphics memory behind) the fill stops until a restart.
const MAX_STUCK: usize = 3;

/// The photos given up on since launch, in `pathkey::canon` form. They are not drawn again unless edited.
static STUCK: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn stuck() -> MutexGuard<'static, Vec<String>> {
    STUCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether `photo`'s draw was given up on (the gold dot's hover card says so).
pub fn timed_out(photo: &str) -> bool {
    let key = storylight_ingest::pathkey::canon(photo);
    stuck().contains(&key)
}

/// The notice that stands once the fill has stopped, for the health tick; None while it is drawing.
pub fn stopped_notice() -> Option<&'static str> {
    (stuck().len() >= MAX_STUCK).then_some("The graphics driver stopped answering, so Storylight stopped drawing previews. Restart Storylight.")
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
    let missing: Vec<(usize, &String)> = paths.iter().enumerate().filter(|(_, p)| !rendered::has_current(cat, p) && !timed_out(p)).collect();
    let n = missing.len();
    if n == 0 || stopped_notice().is_some() {
        return 0;
    }
    enqueue_missing(&mut lock(), collection, &missing);
    ensure_worker(cat.clone());
    fill().1.notify_all();
    n
}

/// Queue `missing` (place in shooting order, path) of `collection`, leaving a photo that already waits where it is.
fn enqueue_missing(s: &mut State, collection: &str, missing: &[(usize, &String)]) {
    let waiting: std::collections::HashSet<String> = s.todo.iter().map(|i| i.photo.clone()).collect();
    let mut added = 0;
    for &(order, p) in missing {
        if waiting.contains(p) {
            continue;
        }
        s.todo.push(Item { photo: p.clone(), collection: collection.to_string(), order: order as u64, urgent: false, queued: Instant::now() });
        added += 1;
    }
    if added == 0 {
        return;
    }
    if s.task.is_none() {
        open_task(s, format!("Draw pictures for {}", crate::applog::base(collection)));
        s.total = 0;
    }
    s.total += added;
    tell_total(s);
}

/// Queue (or move up) photos whose edit settled.
fn enqueue_edited(s: &mut State, paths: &[String]) {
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
        open_task(s, "Draw pictures".to_string());
        s.total = s.todo.len();
    }
    tell_total(s);
}

/// A new Tasks row for the fill's work.
fn open_task(s: &mut State, label: String) {
    s.task = Some(tasks::Active::start(&tasks::Spec { kind: "render", label, resource: tasks::Resource::GpuDecode, class: tasks::Class::Chore, total: 0, writes_disk: true }));
    s.done = 0;
    s.late = 0;
    s.started = Some(Instant::now());
}

/// The row's "n / total" follows what has been queued (#1166).
fn tell_total(s: &State) {
    if let Some(active) = s.task.as_ref() {
        tasks::set_total(active.id(), s.total);
    }
}

/// Whether the render fill has `photo` waiting to be drawn (the gold dot's hover card, #1032).
pub fn queued(photo: &str) -> bool {
    let key = storylight_ingest::pathkey::canon(photo);
    lock().todo.iter().any(|i| storylight_ingest::pathkey::canon(&i.photo) == key)
}

/// An edit settled on these photos: draw them now (their old render stays on the tile until it
/// lands).
pub fn refresh(cat: &Arc<Catalog>, paths: &[String]) {
    if let Some(notice) = stopped_notice() {
        for p in paths {
            say_failed(p, notice);
        }
        return;
    }
    enqueue_edited(&mut lock(), paths);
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


/// The fill as the gates see it (#986 A3-4): a HEAVY draw on the processor and the graphics card that waits while JW is in Develop. One table
/// entry, so #1002's numbers move it with one line (#980: render-fill HEAVY).
pub const FILL_KIND: Kind = Kind {
    weights: Weights { cpu: Some(Class::Heavy), gpu: Some(Class::Heavy), memory: None, disk: None },
    holds_for_develop: true,
};

/// Whether the drawing worker waits before the next picture (#986 A3-4, #382), by the place function: whether the picture of a photo in `place` waits now. The gate table decides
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
                    end_task(&mut s);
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
                // the best photo's place and the gate table decide (#986 A3-4); the photo is chosen first, so a photo JW waits on is drawn at red
                let it = &s.todo[i];
                let held = hold_fill_for(work::fill_place(&it.photo, &it.collection), band, disk_full, in_develop, edited);
                // #1163: no picture starts while someone is typing, not even an edited one
                let typing = crate::develop_input::typing_left_ms();
                crate::background_gpu::held(typing > 0);
                if held || typing > 0 {
                    let nap = if typing > 0 { typing } else { 1500 };
                    s = fill().1.wait_timeout(s, Duration::from_millis(nap)).unwrap_or_else(|e| e.into_inner()).0;
                    continue;
                }
                break s.todo.remove(i);
            }
        };
        draw_one(&cat, &item, DRAW_LIMITS);
    }
}

/// The Tasks row's end: done, or failed when a draw of it was given up on.
fn end_task(s: &mut State) {
    let Some(active) = s.task.take() else { return };
    let secs = s.started.map_or(0, |t| t.elapsed().as_millis()) as f64 / 1000.0;
    match (stopped_notice(), s.late) {
        (Some(notice), late) if late > 0 => active.fail(notice),
        (_, 0) => active.finish(&format!("{} drawn in {secs:.0} s", s.done)),
        (_, late) => active.fail(&format!("{} drawn; {late} not drawn: drawing timed out (the graphics driver did not answer)", s.done.saturating_sub(late))),
    }
}

/// How a watched draw ended.
#[derive(Debug, PartialEq)]
enum Drawn<T = ()> {
    Done(T),
    Failed(String),
    /// Given up on, at this stage.
    Stuck(&'static str),
}

/// What a photo's tile or view says when its draw was given up on.
const TIMED_OUT: &str = "drawing timed out (the graphics driver did not answer)";

/// Run `draw` of `photo` on a thread of its own, and leave that thread behind if it does not come back (#1165): a thread inside
/// a driver call cannot be stopped. Its graphics engine is given up with it, so the next draw makes a new one.
fn watched<T: Send + 'static>(who: &'static str, photo: &str, limits: Limits, draw: impl FnOnce() -> Result<T, String> + Send + 'static) -> Drawn<T> {
    let stage = crate::draw_watch::Stage::new(Mutex::new("starting"));
    let (tx, rx) = std::sync::mpsc::channel();
    let (name, shared) = (crate::applog::base(photo).to_string(), stage.clone());
    let late_name = name.clone();
    let started = Instant::now();
    let thread = crate::spawn::spawn_named(crate::draw_watch::DRAW_THREAD, crate::spawn::Kind::Worker, crate::spawn::Prio::Lower, move || {
        crate::draw_watch::adopt(shared);
        if tx.send(draw()).is_err() {
            crate::applog::warn(who, &format!("{late_name}: the draw that was given up on came back after {} s", started.elapsed().as_secs()));
        }
    });
    let thread = match thread {
        Ok(t) => t.thread().id(),
        Err(e) => return Drawn::Failed(format!("could not start the drawing thread: {e}")),
    };
    let ended = |made: Result<Result<T, String>, RecvTimeoutError>| match made {
        Ok(Ok(v)) => Some(Drawn::Done(v)),
        Ok(Err(why)) => Some(Drawn::Failed(why)),
        Err(RecvTimeoutError::Disconnected) => Some(Drawn::Failed("drawing it crashed".into())),
        Err(RecvTimeoutError::Timeout) => None,
    };
    if let Some(d) = ended(rx.recv_timeout(limits.warn)) {
        return d;
    }
    crate::applog::warn(who, &format!("{name}: still not drawn after {} s, {}", limits.warn.as_secs(), crate::draw_watch::read(&stage)));
    crate::export::suspect_engine_of(thread);
    if let Some(d) = ended(rx.recv_timeout(limits.give_up.saturating_sub(limits.warn))) {
        return d;
    }
    crate::export::abandon_engine_of(thread);
    let at = crate::draw_watch::read(&stage);
    crate::applog::warn(who, &format!("{name}: drawing timed out after {} s, {at}; given up, and the next photo gets a new graphics engine", limits.give_up.as_secs()));
    rendered::mark_failed(photo);
    stuck().push(storylight_ingest::pathkey::canon(photo));
    Drawn::Stuck(at)
}

/// The render fill's draw of `photo`, watched.
fn draw_watched(cat: &Arc<Catalog>, photo: &str, limits: Limits) -> Drawn {
    let (cat, path) = (cat.clone(), photo.to_string());
    watched("render-fill", photo, limits, move || rendered::render(&cat, &path, rendered::LONG_EDGE).map(|_| ()))
}

/// A draw someone is looking at (`rendered://`: full view, preview-view, their 1:1 window), watched like the fill's (#1172). It blocks:
/// call it from a blocking thread. Refused once the fill has stopped, so no further thread can be left behind.
pub fn draw_for_view<T: Send + 'static>(photo: &str, draw: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    draw_for_view_within(photo, DRAW_LIMITS, draw)
}

fn draw_for_view_within<T: Send + 'static>(photo: &str, limits: Limits, draw: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    if let Some(notice) = stopped_notice() {
        return Err(notice.to_string());
    }
    match watched("rendered", photo, limits, draw) {
        Drawn::Done(v) => Ok(v),
        Drawn::Failed(why) => Err(why),
        Drawn::Stuck(_) => Err(TIMED_OUT.to_string()),
    }
}

/// Tell the page that `photo`'s picture will not come, and why: its tile stops waiting (#1172).
fn say_failed(photo: &str, why: &str) {
    #[cfg(test)]
    SAID_FAILED.lock().unwrap_or_else(|e| e.into_inner()).push((photo.to_string(), why.to_string()));
    crate::bus_bridge::publish("rendered/failed", serde_json::json!({ "path": photo, "why": why }));
}

/// What [`say_failed`] has said, for the tests.
#[cfg(test)]
static SAID_FAILED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Draw one queued photo and count it.
fn draw_one(cat: &Arc<Catalog>, item: &Item, limits: Limits) {
    // Behind the thumbnail decodes and the like for the GPU, and the health trickle at orange.
    let permit = tauri::async_runtime::block_on(tasks::acquire_as(tasks::Resource::GpuDecode, "fill", Some(&item.photo)));
    if !item.urgent {
        tasks::trickle_for_item(tasks::Resource::GpuDecode);
    }
    // #1163: typing may have begun while it waited for its turn: the draw waits too, with the permit given back so a picture JW asks
    // for is not behind it
    if crate::develop_input::typing_left_ms() > 0 {
        drop(permit);
        lock().todo.push(item.clone());
        return;
    }
    let drawing = Instant::now();
    // #1163: the page is told, for its key-to-paint line. Held here, not on the drawing thread: a draw given up on never
    // ends, and would leave the page told "busy" for good.
    let gpu = crate::background_gpu::running();
    let drawn = draw_watched(cat, &item.photo, limits);
    drop(gpu);
    drop(permit);
    if item.urgent {
        // How long an edited photo's tile waited, and for what (#699): the log is where this gets measured.
        let (total, drew) = (item.queued.elapsed().as_millis(), drawing.elapsed().as_millis());
        crate::applog::proc(&format!("render-fill: edited {} drawn {total} ms after it settled ({} ms waiting for Develop or the GPU, {drew} ms drawing)", crate::applog::base(&item.photo), total.saturating_sub(drew)));
    }
    match &drawn {
        Drawn::Done(()) => {}
        Drawn::Failed(why) => {
            crate::applog::warn("render-fill", &format!("{}: {why}", crate::applog::base(&item.photo)));
            say_failed(&item.photo, why);
        }
        Drawn::Stuck(_) => say_failed(&item.photo, TIMED_OUT),
    }
    {
        let mut s = lock();
        s.done += 1;
        if matches!(drawn, Drawn::Stuck(_)) {
            s.late += 1;
        }
        if let Some(active) = s.task.as_ref() {
            tasks::progress(active.id(), s.done);
        }
        if let Some(notice) = stopped_notice() {
            for it in s.todo.iter().filter(|i| i.urgent) {
                say_failed(&it.photo, notice); // its tile is waiting, and nothing will draw it
            }
            s.todo.clear();
            end_task(&mut s);
        }
    }
    if drawn == Drawn::Done(()) {
        crate::bus_bridge::publish("rendered/ready", serde_json::json!({ "path": item.photo }));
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

    /// #986 A3-4: by the place function, a draw in place 1 runs at red (§11.4) and every other place waits there; Develop and a full disk hold
    /// as they do today.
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

    /// Small pictures in a catalog and cache of the test's own, and a Tasks row for `total` of them.
    fn shoot(name: &str, total: usize) -> (std::path::PathBuf, Arc<Catalog>, Vec<String>, storylight_ingest::localdata::LocalDataRedirect) {
        let root = std::env::temp_dir().join(format!("sl-fill-stuck-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        cat.collection_add(&storylight_ingest::pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        let photos = (0..total)
            .map(|n| {
                let file = coll.join(format!("{name}{n}.png"));
                image::RgbImage::from_fn(96, 64, |x, y| image::Rgb([(x * 2) as u8, (y * 3) as u8, 90])).save(&file).unwrap();
                file.to_string_lossy().into_owned()
            })
            .collect();
        stuck().clear();
        let mut s = lock();
        s.task = Some(tasks::Active::start(&tasks::Spec { kind: "render", label: name.to_string(), resource: tasks::Resource::GpuDecode, class: tasks::Class::Chore, total, writes_disk: true }));
        (s.total, s.done, s.late) = (total, 0, 0);
        drop(s);
        (root, cat, photos, cache)
    }

    /// Make the next draw of `photo` stay in the engine until the returned sender is dropped.
    fn hang(photo: &str) -> std::sync::mpsc::Sender<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        crate::export::HANG.lock().unwrap().push((photo.to_string(), rx));
        tx
    }

    fn row(label: &str) -> (String, String) {
        let t = tasks::list().into_iter().find(|t| t.label == label).expect("the row");
        (t.state.to_string(), t.detail.clone())
    }

    /// #1165: a draw that never returns, with two photos behind it and an export started meanwhile.
    #[test]
    fn a_draw_that_never_comes_back_is_given_up_and_the_next_ones_are_drawn() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("a stuck draw") {
            return;
        }
        let (root, cat, photos, _cache) = shoot("late", 4);
        let release = hang(&photos[0]);
        let export = {
            let (cat, photo) = (cat.clone(), photos[3].clone());
            std::thread::spawn(move || {
                while !crate::export::HANG.lock().unwrap().is_empty() {
                    std::thread::sleep(Duration::from_millis(20));
                }
                crate::export::develop_photo(&cat, &photo, Some(64), &Default::default(), &mut |_, _| true).map(|d| d.image.w)
            })
        };
        let limits = Limits { warn: Duration::from_secs(1), give_up: Duration::from_secs(15) };
        for (n, p) in photos[..3].iter().enumerate() {
            draw_one(&cat, &item(p, n as u64), limits);
        }
        end_task(&mut lock());
        assert_eq!(export.join().unwrap().map_err(|f| f.message()), Ok(64), "the export started meanwhile finishes");
        assert!(!rendered::has_current(&cat, &photos[0]) && timed_out(&photos[0]));
        assert!(rendered::has_current(&cat, &photos[1]) && rendered::has_current(&cat, &photos[2]), "the two behind it are drawn");
        assert_eq!(row("late"), ("error".to_string(), "2 drawn; 1 not drawn: drawing timed out (the graphics driver did not answer)".to_string()));
        assert_eq!(stopped_notice(), None, "one stuck draw does not stop the fill");
        assert_eq!(start(&cat, "shoot", &photos[..1]), 0, "a photo given up on is not queued again");
        drop(release);
        stuck().clear();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1165: at most three threads are ever left behind; then the fill stops and says so.
    #[test]
    fn after_three_stuck_draws_the_fill_stops_and_says_why() {
        let _own = crate::export::engine_test_lock();
        if !crate::export::gpu_or_skip("three stuck draws") {
            return;
        }
        let (root, cat, photos, _cache) = shoot("dead", 4);
        let release: Vec<_> = photos.iter().map(|p| hang(p)).collect();
        lock().todo.push(item(&photos[3], 3));
        let limits = Limits { warn: Duration::from_secs(1), give_up: Duration::from_secs(8) };
        for (n, p) in photos[..3].iter().enumerate() {
            draw_one(&cat, &item(p, n as u64), limits);
        }
        let notice = stopped_notice().expect("the notice stands");
        assert!(lock().todo.is_empty(), "nothing more is drawn, so no fourth thread is left behind");
        assert_eq!(row("dead"), ("error".to_string(), notice.to_string()));
        assert_eq!(start(&cat, "shoot", &photos[3..]), 0);
        refresh(&cat, &photos[3..]);
        assert!(lock().todo.is_empty() && lock().task.is_none(), "an edit does not start it again either");
        crate::export::HANG.lock().unwrap().clear();
        drop(release);
        stuck().clear();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1166: the row read "424 / 0": the fill counted its photos and never told the task.
    #[test]
    fn the_drawing_tasks_total_follows_a_second_start_and_a_refresh() {
        let total = |label: &str| tasks::list().into_iter().find(|t| t.label == label).expect("the row").total;
        let mut s = State::default();
        let p: Vec<String> = (0..4).map(|n| format!("E:/total1166/{n}.cr3")).collect();
        enqueue_missing(&mut s, "E:/total1166", &[(0, &p[0]), (1, &p[1])]);
        let label = "Draw pictures for total1166";
        assert_eq!(total(label), 2);
        enqueue_missing(&mut s, "E:/total1166", &[(1, &p[1]), (2, &p[2])]);
        assert_eq!(total(label), 3, "the one already waiting is not counted again");
        enqueue_edited(&mut s, &p[2..]);
        assert_eq!(total(label), 4, "an edit of a waiting photo moves it up; a new one is added");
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

    /// #1172: a full-view draw that never comes back is given up on, so its view can offer Retry, and it counts toward the stop.
    #[test]
    fn a_hung_draw_someone_is_looking_at_is_given_up() {
        let _own = crate::export::engine_test_lock();
        stuck().clear();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let limits = Limits { warn: Duration::from_millis(100), give_up: Duration::from_millis(400) };
        let made = draw_for_view_within("c:/x/hung.cr3", limits, move || {
            let _ = held.recv();
            Ok(())
        });
        assert_eq!(made, Err(TIMED_OUT.to_string()));
        assert!(timed_out("c:/x/hung.cr3"));
        assert_eq!(draw_for_view_within("c:/x/fine.cr3", limits, || Ok(7)), Ok(7));
        stuck().extend(["b".to_string(), "c".to_string()]);
        assert_eq!(draw_for_view_within("c:/x/more.cr3", limits, || Ok(7)), Err(stopped_notice().unwrap().to_string()), "stopped: no more threads");
        stuck().clear();
        drop(release);
    }

    /// #1172: a tile waiting for an edited photo hears that its draw failed.
    #[test]
    fn a_draw_that_fails_says_so() {
        let _own = crate::export::engine_test_lock();
        let (root, cat, _photos, _cache) = shoot("nope", 1);
        let gone = root.join("not-there.jpg").to_string_lossy().into_owned();
        draw_one(&cat, &item(&gone, 0), DRAW_LIMITS);
        assert!(SAID_FAILED.lock().unwrap().iter().any(|(p, why)| *p == gone && !why.is_empty()));
        let _ = std::fs::remove_dir_all(&root);
    }
}

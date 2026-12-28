//! Tauri commands for the library view: catalog → collection → grouping → image.

use std::sync::Arc;
use std::path::{Path, PathBuf};

use storylight_ingest as ing;
use storylight_library as lib;

use crate::applog;
use crate::home_mix;
use crate::CatalogState;

// Scope tag for grouping-level names / merges / splits in the catalog, defined once (LIB-87).
use crate::commands::name::SCOPE;

/// The bus topic that pauses/resumes a collection's background scan. Carries
/// `{ path, paused }`. A running scan subscribes to it (see
/// `scan_job`) and reacts to the one addressed to its own
/// collection: a broadcast, so there is no map of running scans to keep, and any
/// subscriber (a future re-prioritiser, the panel) can watch it.
const TOPIC_PAUSE: &str = "control/pause";

/// "Stop doing things" / "carry on": the moment the user starts stacking, the UI
/// calls this for the collection they're in; the scan parks its workers and
/// stops repainting until the resume. Principle 3 — an action preempts the chore
/// — and continue-don't-cancel: the scan resumes where it left off.
///
/// Now a published message, not a point-to-point send. The scan itself filters
/// for its own collection; a pause for a collection with no running scan simply
/// reaches nobody, which is the intended no-op.
#[tauri::command]
pub fn library_pause_background(path: String, paused: bool) {
    // A pause is a lease (#255): it lapses unless the screen renews it, so a screen that never says "carry on" cannot
    // leave the scan, and every chore behind it, parked for good.
    crate::pause::note(&path, paused);
    crate::bus_bridge::publish(TOPIC_PAUSE, serde_json::json!({ "path": path, "paused": paused }));
}

/// The resume for a pause that lapsed (the lease watchdog's).
pub fn resume_background(path: &str) {
    crate::bus_bridge::publish(TOPIC_PAUSE, serde_json::json!({ "path": path, "paused": false }));
}

/// The key a collection's scan matches pause messages against (`TOPIC_PAUSE`'s `path`): its canonical key, so the
/// UI's path matches the scan's whatever the slashes, the case or a trailing separator. (There is no per-scan mailbox
/// any more; the scan listens on the bus.)
pub(crate) fn pathkey_of(path: &str) -> String {
    ing::pathkey::canon(path)
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// The collections at the top of the library — the ones no other collection
/// contains.
///
/// A collection inside another is reached by opening its parent
/// (`library_child_collections`), so listing it here too would show it twice
/// and bury everything else: with all 120 rows flat, `Safari` sat among its
/// own twelve children and 33 scratch directories, and was genuinely hard to
/// find. Nesting only helps if the root stops repeating what the nesting
/// already shows.
#[tauri::command(async)]
pub fn library_collections(
    cat: tauri::State<'_, CatalogState>,
    state: tauri::State<'_, crate::privacy::PrivacyState>,
    set: Option<String>,
) -> Result<Vec<crate::privacy::CollectionTile>, String> {
    // The collection-set-view to list (#707): "library" (the default), "archived" or "sensitive".
    let set = set.unwrap_or_else(|| "library".into());
    if !crate::privacy::SETS.contains(&set.as_str()) {
        return Err(format!("unknown collection set: {set}"));
    }
    let all = cat.0.collection_privacy_all().map_err(err)?;
    let described = top_described(&cat.0, &set)?;
    let now = std::time::Instant::now();
    let reach = crate::reach::Reach::new(&cat.0);
    let tiles = described
        .into_iter()
        .map(|c| {
            let p = all.get(&ing::pathkey::canon(&c.path)).cloned().unwrap_or_default();
            let overflow = reach.is_read_only(&c.path);
            let place = reach.place_of(&c.path);
            let mut t = crate::privacy::tile(c, &p, &state, now);
            t.overflow = overflow;
            t.place = place;
            t
        })
        .collect();
    Ok(tiles)
}

/// The collections of `set`'s top level as their cards say them: dated by their photos, newest first. A listed folder's card is its
/// loose photos' alone (#1128, #1171): with none (they were moved or removed) it has no card, and its dates are not its folders'.
fn top_described(cat: &storylight_catalog::Catalog, set: &str) -> Result<Vec<lib::Collection>, String> {
    let entries = top_entries(cat, set)?;
    let listed = crate::privacy::listed_folders(&cat.settings(), &cat.collection_privacy_all().map_err(err)?);
    let is_listed = |c: &lib::Collection| listed.contains(&ing::pathkey::canon(&c.path));
    let mut out = dated_by_exif(cat, crate::reach::collections_described(cat, &entries));
    out.retain(|c| c.count > 0 || !is_listed(c));
    for c in out.iter_mut().filter(|c| is_listed(c)) {
        let taken: Vec<i64> = cat.images_of(&c.path).map_err(err)?.into_iter().filter_map(|i| i.captured_at).collect();
        if let (Some(lo), Some(hi)) = (taken.iter().min(), taken.iter().max()) {
            (c.start, c.end) = (fmt_local(*lo), fmt_local(*hi));
        }
    }
    out.sort_by(|a, b| b.start.cmp(&a.start));
    Ok(out)
}

/// The rows of `set`'s top level, as (folder, name, cover): what `library_collections` draws.
fn top_entries(cat: &storylight_catalog::Catalog, set: &str) -> Result<Vec<(String, String, Option<String>)>, String> {
    let rows = cat.collections().map_err(err)?;
    let paths: Vec<String> = rows.iter().map(|(p, ..)| ing::pathkey::canon(p)).collect();
    let all = cat.collection_privacy_all().map_err(err)?;
    let privs: Vec<_> = paths.iter().map(|p| all.get(p).cloned().unwrap_or_default()).collect();
    // Top level of the set = a member with no other member above it, a listed folder aside (#1128).
    let listed = crate::privacy::listed_folders(&cat.settings(), &all);
    let top = crate::privacy::top_of_set(set, &paths, &privs, &listed);
    Ok(rows
        .iter()
        .enumerate()
        .filter(|(i, _)| top[*i])
        .map(|(i, (path, name, _source, cover))| {
            let name = if listed.contains(&paths[i]) { listed_folder_card_name(name) } else { name.clone() };
            (path.clone(), name, cover.clone())
        })
        .collect())
}

/// What the card of a listed folder's own photos (those directly in it) is called: the folder's name. The one place to say otherwise.
pub(crate) fn listed_folder_card_name(folder_name: &str) -> String {
    folder_name.to_string()
}

/// The folders Storylight looks in (Settings > Organize) and whether each is there now (#884, #896): `[{path, online, writable}]`, in the list's order.
#[tauri::command(async)]
pub fn folder_states(cat: tauri::State<'_, CatalogState>) -> Result<Vec<crate::reach::PlaceState>, String> {
    Ok(crate::reach::folder_states(&cat.0.settings()))
}

/// Every photo of a collection that the catalog holds (#871, the Library page's Photos view), as `[path, file name]` in shooting order (capture time,
/// then path). Read from the catalog alone, so a root of hundreds of collections costs one query each, asked for as they scroll into view.
pub fn collection_photos(cat: &storylight_catalog::Catalog, path: &str) -> Vec<(String, String)> {
    let mut photos = cat.images_of(path).unwrap_or_default();
    let gone = crate::missing::in_dir(cat, path);
    photos.retain(|i| lib::is_media_path(Path::new(&i.path)) && !gone.contains(&i.filename.to_lowercase()));
    photos.sort_by(|a, b| (a.captured_at, &a.path).cmp(&(b.captured_at, &b.path)));
    photos.into_iter().map(|i| (i.path, i.filename)).collect()
}

/// The photos of the collections at `paths` (#871): `{path: [[photo, file name], ...]}`; a Locked collection that is not open answers an empty list.
#[tauri::command(async)]
pub fn library_grid(
    cat: tauri::State<'_, CatalogState>,
    state: tauri::State<'_, crate::privacy::PrivacyState>,
    paths: Vec<String>,
) -> Result<std::collections::HashMap<String, Vec<(String, String)>>, String> {
    let privacy = cat.0.collection_privacy_all().map_err(err)?;
    let now = std::time::Instant::now();
    Ok(paths
        .into_iter()
        .map(|p| {
            let mine = privacy.get(&ing::pathkey::canon(&p)).cloned().unwrap_or_default();
            let photos = if mine.locked && !state.is_open(&mine, now) { Vec::new() } else { collection_photos(&cat.0, &p) };
            (p, photos)
        })
        .collect())
}

/// How many photos a Print (the Library page's stack of one collection, #871) fans out.
const PRINT_PHOTOS: usize = 5;

/// The photos a collection's Print shows (#871): its picks first, then the first frame of each stack, then the rest in shooting order, spread
/// across the folder; at most [`PRINT_PHOTOS`], paths as the catalog keeps them. Read from the catalog alone (no folder is listed), so a root of
/// hundreds of collections costs a few queries each. A collection that is Locked and not open, or not in the paths given, answers nothing.
pub fn print_photos(cat: &storylight_catalog::Catalog, path: &str) -> Vec<String> {
    let mut photos = cat.images_of(path).unwrap_or_default();
    let gone = crate::missing::in_dir(cat, path);
    photos.retain(|i| !gone.contains(&i.filename.to_lowercase()));
    // A DNG is never a sample while the folder has another kind of photo (#792).
    if photos.iter().any(|i| !lib::is_dng(Path::new(&i.path))) {
        photos.retain(|i| !lib::is_dng(Path::new(&i.path)));
    }
    photos.sort_by(|a, b| (a.captured_at, &a.path).cmp(&(b.captured_at, &b.path)));
    let own: std::collections::HashSet<&str> = photos.iter().map(|i| i.path.as_str()).collect();
    let flags = cat.flags_under(path).unwrap_or_default();
    let picks: Vec<String> = photos.iter().filter(|i| flags.get(&i.path) == Some(&1)).map(|i| i.path.clone()).collect();
    let covers: Vec<String> = cat
        .stacks_for(path)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| s.files.into_iter().map(|f| ing::pathkey::canon(&f)).find(|f| own.contains(f.as_str())))
        .collect();
    let rest: Vec<String> = spread_indices(photos.len(), PRINT_PHOTOS).into_iter().map(|i| photos[i].path.clone()).collect();
    let mut out: Vec<String> = Vec::new();
    // each tier is spread over its own length, so a tier of twenty gives its first, middle and last ones, not the first five
    for tier in [picks, covers, rest] {
        for i in spread_indices(tier.len(), PRINT_PHOTOS) {
            if out.len() < PRINT_PHOTOS && !out.contains(&tier[i]) {
                out.push(tier[i].clone());
            }
        }
    }
    out
}

/// The Print photos of the collections at `paths` (#871): `{path: [photo, ...]}`, a Locked collection that is not open answering an empty list.
#[tauri::command(async)]
pub fn library_prints(
    cat: tauri::State<'_, CatalogState>,
    state: tauri::State<'_, crate::privacy::PrivacyState>,
    paths: Vec<String>,
) -> Result<std::collections::HashMap<String, Vec<String>>, String> {
    let privacy = cat.0.collection_privacy_all().map_err(err)?;
    let now = std::time::Instant::now();
    Ok(paths
        .into_iter()
        .map(|p| {
            let mine = privacy.get(&ing::pathkey::canon(&p)).cloned().unwrap_or_default();
            let photos = if mine.locked && !state.is_open(&mine, now) { Vec::new() } else { print_photos(&cat.0, &p) };
            (p, photos)
        })
        .collect())
}

/// `collections` with their EXIF capture dates where the catalog has them, newest
/// first by those dates: a folder that arrived by copy shows when it was shot, and
/// sorts there, not by its copy time (#307).
fn dated_by_exif(cat: &storylight_catalog::Catalog, mut collections: Vec<lib::Collection>) -> Vec<lib::Collection> {
    for c in &mut collections {
        apply_exif_dates(cat, c);
    }
    collections.sort_by(|a, b| b.start.cmp(&a.start));
    collections
}

/// Is this folder mostly portrait? One aggregate over the stored dimensions (#141);
/// `None` until the EXIF pass has reached it.
fn portrait_of(cat: &storylight_catalog::Catalog, path: &str) -> Option<bool> {
    match cat.orientation_counts_under(path) {
        Ok((pt, ls)) if pt + ls > 0 => Some(pt > ls),
        _ => None,
    }
}

/// The collections that sit directly inside `path`.
///
/// A collection is a folder, so a folder can hold both frames of its own and
/// other collections — `2025/Safari` has 4022 frames *and* twelve child
/// collections carved out of the same shoot (Butterflies, Zebra, …), with no
/// overlap between them. Opening it therefore shows the collections inside it
/// first and its own stacks below, and the child tiles are the same tiles the
/// Welcome screen uses, so a collection looks like itself wherever you meet it.
///
/// A child is a collection whose NEAREST collection above it is `path` (#61): `Safari/Butterflies` is Safari's child, and so is
/// `Safari/2025/Day 3/Birds` when `Safari/2025` and `Safari/2025/Day 3` are plain folders, not collections (the library root hides
/// every collection that has a collection above it, so such a one would show nowhere). A collection with another collection between
/// it and `path` belongs to that one, not to this.
#[tauri::command(async)]
pub fn library_child_collections(
    cat: tauri::State<'_, CatalogState>,
    state: tauri::State<'_, crate::privacy::PrivacyState>,
    path: String,
) -> Result<Vec<CollCard>, String> {
    child_cards(&cat.0, &state, &path)
}

/// The collection nearest above `p` (the longest of `all` that is a folder above it), if any. Both in the canonical spelling (`pathkey::canon`).
fn nearest_collection_above<'a>(all: &'a [String], p: &str) -> Option<&'a str> {
    all.iter().map(String::as_str).filter(|a| *a != p && p.strip_prefix(*a).is_some_and(|rest| rest.starts_with('/'))).max_by_key(|a| a.len())
}

fn child_cards(cat: &storylight_catalog::Catalog, state: &crate::privacy::PrivacyState, path: &str) -> Result<Vec<CollCard>, String> {
    let prefix = ing::pathkey::dir_prefix(path);
    let me = ing::pathkey::canon(path);
    // A listed folder is never a parent (#1128): what is under it is at the top level. (A locked one is: see `listed_folders`.)
    let privacy = cat.collection_privacy_all().map_err(err)?;
    if crate::privacy::listed_folders(&cat.settings(), &privacy).contains(&me) {
        return Ok(Vec::new());
    }
    let registered = cat.collections().map_err(err)?;
    // `path` counts as a collection above its children whether or not it is registered (the strip is asked for the open collection)
    let mut all: Vec<String> = registered.iter().map(|(p, ..)| ing::pathkey::canon(p)).collect();
    if !all.contains(&me) {
        all.push(me.clone());
    }
    // A child that is Archived or Sensitive when its parent is not shows in its own set, not under the parent (#707).
    let parent = privacy.get(&ing::pathkey::canon(path)).cloned().unwrap_or_default();
    let now = std::time::Instant::now();
    let mut reach = crate::reach::Reach::new(cat);
    let mut out: Vec<CollCard> = registered
        .into_iter()
        .filter_map(|(p, name, _source, cover)| {
            // Below `path` with no other collection between (folders that are not collections are not levels), and still on disk:
            // a stale row for a folder that has been deleted should not become an unopenable tile.
            let canon = ing::pathkey::canon(&p);
            let rest = canon.strip_prefix(prefix.as_str())?.to_string();
            if rest.is_empty() || nearest_collection_above(&all, &canon) != Some(me.as_str()) || reach.state(&p) == crate::reach::State::Missing {
                return None; // (an OFFLINE child keeps its tile, #870)
            }
            if !crate::privacy::child_listed_with(&parent, &privacy.get(&ing::pathkey::canon(&p)).cloned().unwrap_or_default()) {
                return None;
            }
            let mine = privacy.get(&ing::pathkey::canon(&p)).cloned().unwrap_or_default();
            // A locked collection that is not open shows its name and nothing of what is in it (#707): no frames, no count, no dates.
            if mine.locked && !state.is_open(&mine, now) {
                return Some(CollCard {
                    count: 0,
                    start: String::new(),
                    end: String::new(),
                    sample: Vec::new(),
                    stacks: Vec::new(),
                    portrait: None,
                    path: ing::pathkey::canon(&p),
                    name,
                    locked: true,
                    closed: true,
                    sensitive: mine.sensitive,
                    tier: "",
                });
            }
            if reach.from_catalog(&p) {
                // An Overflow or offline collection is answered from the catalog: its folder is never listed (#870, the survey's B3)
                let st = reach.state(&p);
                let c = crate::reach::describe_from_catalog(cat, &p, &name, cover.as_deref(), st);
                return Some(CollCard {
                    count: c.count, // counted in photos already (`describe_from_catalog`)
                    start: c.start,
                    end: c.end,
                    sample: print_photos(cat, &p),
                    stacks: Vec::new(),
                    portrait: portrait_of(cat, &p),
                    path: ing::pathkey::canon(&p),
                    name,
                    locked: mine.locked,
                    closed: false,
                    sensitive: mine.sensitive,
                    tier: "",
                });
            }
            let files = lib::media_listing(&p); // one read of the folder for all three (#299)
            let mut c = lib::describe_collection_from(&p, &name, cover.as_deref(), &files);
            c.count -= folded_among(&units_stored(cat, &p).unwrap_or_default(), &files); // a bracket is one photo (#1113)
            apply_exif_dates(cat, &mut c); // #307: the shoot's dates, as on Welcome
            Some(CollCard {
                count: c.count,
                start: c.start,
                end: c.end,
                sample: sample_frames(&files, 6),
                stacks: scene_samples(&files, 4, 120),
                portrait: portrait_of(cat, &p),
                path: c.path,
                name: c.name,
                locked: mine.locked,
                closed: false,
                sensitive: mine.sensitive,
                tier: "",
            })
        })
        .collect();
    // Newest first, matching Welcome and the library root.
    out.sort_by(|a, b| b.start.cmp(&a.start));
    Ok(out)
}

// Pinning a collection's cover is a message now: the `stack.cover.set` request,
// received by `commands::cover` (which records it for undo and replies with
// `describe_with_cover`).

/// A collection re-described with `cover` pinned, so a caller can repaint.
pub(crate) fn describe_with_cover(
    cat: &storylight_catalog::Catalog,
    collection_path: &str,
    cover: Option<&str>,
) -> Result<lib::Collection, String> {
    // The display name can differ from the folder name (an import's is its
    // event name), so look it up rather than re-derive it from the path.
    let name = cat
        .collections()
        .map_err(err)?
        .into_iter()
        .find(|(p, ..)| p.eq_ignore_ascii_case(collection_path))
        .map(|(_, name, ..)| name)
        .unwrap_or_else(|| ing::pathkey::display_name(collection_path));
    Ok(crate::reach::describe(cat, &mut crate::reach::Reach::new(cat), collection_path, &name, cover))
}

/// A folder described, with its path in the canonical keep-case form (forward
/// slashes, no trailing separator), whichever way it was spelled.
fn describe_canonical(path: &str) -> Result<lib::Collection, String> {
    let mut c = lib::describe_folder(path).map_err(err)?;
    c.path = ing::pathkey::canon_keep_case(&c.path);
    Ok(c)
}

#[tauri::command(async)]
pub fn library_describe(
    cat: tauri::State<'_, CatalogState>,
    path: String,
) -> Result<lib::Collection, String> {
    describe_known(&cat.0, &path)
}

/// A folder described the way the library shows it: under its registered display
/// name and pinned cover when it is a collection (an import's name is its event
/// name, not the folder's), else as a plain folder; EXIF dates once stored.
fn describe_known(cat: &storylight_catalog::Catalog, path: &str) -> Result<lib::Collection, String> {
    let keep = ing::pathkey::canon_keep_case(path);
    let key = ing::pathkey::canon(&keep);
    let row = cat.collections().map_err(err)?.into_iter().find(|(p, ..)| ing::pathkey::canon(p) == key);
    let mut c = match row {
        Some((_, name, _, cover)) => crate::reach::describe(cat, &mut crate::reach::Reach::new(cat), &keep, &name, cover.as_deref()),
        None => describe_canonical(path)?,
    };
    apply_exif_dates(cat, &mut c);
    Ok(c)
}

/// Format a unix timestamp as local `%Y-%m-%d %H:%M:%S` — the same shape
/// `describe_collection` uses, so an EXIF-overridden range reads identically.
fn fmt_local(ts: i64) -> String {
    use chrono::{DateTime, Local};
    DateTime::from_timestamp(ts, 0)
        .map(|t| t.with_timezone(&Local).naive_local().format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

/// #60: replace a collection's mtime-based date range with the real EXIF capture
/// range once the EXIF pass has stored capture times for it — so a folder that
/// arrived by copy/export (mtime = copy day) shows when it was actually shot.
/// No-op until then; the mtime range stands.
fn apply_exif_dates(cat: &storylight_catalog::Catalog, c: &mut lib::Collection) {
    if let Ok(Some((lo, hi))) = cat.captured_range_under(&c.path) {
        c.start = fmt_local(lo);
        c.end = fmt_local(hi);
    }
}

/// Everything needed to decorate freshly clustered groupings. Names, merges,
/// splits and stacks ARE editable mid-scan, so this is re-fetched for every
/// partial tick (~1/sec, not the 80ms progress-poll rate) and for the final
/// result — never snapshotted once and reused.
#[derive(Default, Clone)]
struct Decoration {
    names: std::collections::BTreeMap<String, String>,
    merges: Vec<Vec<String>>,
    splits: Vec<(String, String)>,
    stacks: Vec<ing::GroupingStack>,
    /// Filenames (lowercased) removed from Storylight in this collection: still on disk, never listed, grouped or stacked (#859).
    excluded: std::collections::HashSet<String>,
}

fn fetch_decoration(cat: &storylight_catalog::Catalog, path: &str) -> Result<Decoration, String> {
    Ok(Decoration {
        names: cat.names(SCOPE).map_err(err)?,
        merges: cat.merges(SCOPE).map_err(err)?,
        splits: cat.splits(SCOPE).map_err(err)?,
        // Kept stacks only: drafts are re-derived by the clustering this feeds.
        stacks: cat.kept_stacks_for(&path.to_ascii_lowercase()).map_err(err)?,
        excluded: cat.excluded_files(path).map_err(err)?,
    })
}

/// Apply the stored names, merges, splits and manual stacks to freshly clustered
/// groupings. Shared by the sync and progress-reporting scan paths.
fn apply_stored(mut groupings: Vec<lib::Grouping>, path: &str, d: &Decoration) -> Vec<lib::Grouping> {
    let prefix = storylight_catalog::dir_prefix(&path);
    // Photos removed from Storylight are still files in the folder: the clustering found them, so they are taken out here, before
    // anything is named, merged or saved (#859). A grouping left with no frame goes; the others keep their count.
    if !d.excluded.is_empty() {
        for g in &mut groupings {
            g.frames.retain(|f| !d.excluded.contains(&f.filename.to_ascii_lowercase()));
            g.count = g.frames.len();
            if let Some(first) = g.frames.first() {
                if !g.frames.iter().any(|f| f.filename == g.anchor_file) {
                    g.anchor_file = first.filename.clone();
                }
            }
        }
        groupings.retain(|g| !g.frames.is_empty());
    }
    // Splits first: a split can create the anchor a later merge refers to.
    for (key, filename) in &d.splits {
        if key.starts_with(prefix.as_str()) {
            // A cut inside an exposure bracket moves to its edge (split_grouping
            // does it); say so once, so a split that did not land where it was
            // asked can be found in the log.
            let moved = groupings.iter().find(|g| &g.key == key).and_then(|g| {
                let at = g.frames.iter().position(|f| &f.filename == filename)?;
                let to = lib::bracket_snap(&g.frames, at);
                (to != at).then(|| g.frames.get(to).map_or("the end".to_string(), |f| f.filename.clone()))
            });
            if let Some(to) = moved {
                applog::proc(&format!("split inside a bracket at {filename} moved to {to}"));
            }
            groupings = lib::split_grouping(groupings, key, filename, path);
        }
    }
    for set in &d.merges {
        let present: Vec<String> = groupings
            .iter()
            .filter(|g| set.contains(&g.key))
            .map(|g| g.key.clone())
            .collect();
        if present.len() > 1 {
            groupings = lib::merge_groupings(groupings, &present, path);
        }
    }
    // Manual stacks last: they are authoritative sets that override clustering.
    for stack in &d.stacks {
        groupings = lib::extract_stack(groupings, &stack.files, stack.name.clone(), path);
    }
    lib::decorate(&mut groupings, &d.names);
    groupings
}

/// Pick up state carried in XMP sidecars (LR-authored or our own, e.g. after
/// a catalog rebuild) for files the catalog has no fresher row for. Quiet
/// unless something was actually seeded. Used on open and after an import.
pub(crate) fn seed_sidecars(cat: &storylight_catalog::Catalog, dir: &str) {
    if let Ok(seeded) = cat.seed_dir_from_sidecars(Path::new(dir)) {
        let (flags, edits) = seeded.counts();
        if flags + edits > 0 {
            crate::applog::proc(&format!(
                "seeded from sidecars: {flags} flag(s), {edits} edit(s) in {}",
                crate::applog::base(dir)
            ));
        }
        // The flags a sidecar changed are flag changes like any other: one fact for the whole
        // seed, so the screens already showing those photos repaint. A Lightroom pick is the user's.
        crate::commands::flag::publish_changed(&seeded.flag_changes, &seeded.by, storylight_catalog::Actor::User);
    }
}

/// Persist a just-clustered result's draft stacks so the next open reads them
/// instead of re-clustering. Only draft groupings are written; kept stacks
/// already live in the catalog. `incremental` appends the new stacks (the scan
/// only clustered ungrouped images); otherwise it replaces the whole draft set
/// (a full re-cluster). Best-effort; false if the write failed.
fn persist_draft_stacks(
    cat: &storylight_catalog::Catalog,
    path: &str,
    decorated: &[lib::Grouping],
    attempted: &[String],
    incremental: bool,
) -> bool {
    // Incremental persist re-reads the grouped set NOW (not at scan start) and
    // drops any image that has since been placed (stacked, or dragged out) — so
    // what the user did *during* the scan is never overwritten by the chore
    // (principle 3).
    let now_placed: std::collections::HashSet<String> = if incremental {
        cat.entered_files(path).unwrap_or_default()
    } else {
        std::collections::HashSet::new()
    };
    let drafts: Vec<storylight_catalog::NewDraftStack> = decorated
        .iter()
        .filter(|g| !g.is_stack)
        .filter_map(|g| {
            let files: Vec<String> = g
                .frames
                .iter()
                .map(|f| f.filename.clone())
                .filter(|f| !now_placed.contains(&f.to_ascii_lowercase()))
                .collect();
            if files.is_empty() {
                None
            } else {
                Some(storylight_catalog::NewDraftStack { name: g.name.clone(), files })
            }
        })
        .collect();
    let res = if incremental {
        cat.add_draft_stacks(path, &drafts)
    } else {
        cat.replace_draft_stacks(path, &drafts)
    };
    // Every other file the scan handled stays loose in the collection, so it
    // counts as grouped and isn't clustered again. That includes a file it
    // couldn't fingerprint (it shows, with the can't-open message), and only
    // files listed when the scan STARTED: one that arrived mid-scan wasn't
    // grouped, so it gets no entry and the next visit groups it.
    let stacked: std::collections::HashSet<String> =
        drafts.iter().flat_map(|d| d.files.iter()).map(|f| f.to_ascii_lowercase()).collect();
    let loose: Vec<String> = decorated
        .iter()
        .flat_map(|g| g.frames.iter())
        .map(|f| f.filename.clone())
        .chain(attempted.iter().cloned())
        .filter(|f| {
            let lower = f.to_ascii_lowercase();
            !stacked.contains(&lower) && !now_placed.contains(&lower)
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let res = res.and_then(|()| cat.place_loose(path, &loose));
    if let Err(e) = &res {
        applog::warn("proc", &format!("persist draft stacks failed: {e}"));
    }
    res.is_ok()
}

/// A stack the user made while this scan ran takes in the ungrouped photos the
/// scan clustered with it (JW, 2026-08-29): stacking from the partial results
/// is a head start, not a final say. Stacks that existed when the scan started
/// (`before`, by uuid) never grow. `clusters` are the scan's own clusters,
/// before the stored stacks were split out of them. Run before the scan's stacks
/// are saved, which then leave these photos out of the drafts. Blocking.
fn grow_stacks_made_mid_scan(
    cat: &storylight_catalog::Catalog,
    path: &str,
    before: &std::collections::HashSet<String>,
    clusters: &[Vec<String>],
) {
    let Ok(stacks) = cat.stacks_of(path) else { return };
    let collection = storylight_catalog::pathkey::canon_keep_case(path);
    for p in stacks.iter().filter(|p| !before.contains(&p.uuid)) {
        let members: std::collections::HashSet<String> = p.files.iter().map(|f| f.to_ascii_lowercase()).collect();
        let candidates: Vec<String> = clusters
            .iter()
            .filter(|c| c.iter().any(|f| members.contains(&f.to_ascii_lowercase())))
            .flatten()
            .cloned()
            .collect();
        if candidates.is_empty() {
            continue;
        }
        // Re-read inside the write: the user may have changed this stack, or
        // placed one of these photos, since the list above was read. Only
        // photos still without an entry join, added to the stack as it is now.
        let res = cat.transaction(|tx| {
            let coll = tx.collection_row(&collection)?;
            let Some(now) = tx.stack_snap(&p.uuid)? else { return Ok(()) };
            let extra = tx.without_entry(coll, &candidates)?;
            if extra.is_empty() {
                return Ok(());
            }
            // Kept or draft as it is NOW: the user may have kept it meanwhile.
            let actor = if now.draft { storylight_catalog::Actor::Algorithm } else { storylight_catalog::Actor::User };
            let mut files = now.files;
            for f in extra {
                if !files.iter().any(|m| m.eq_ignore_ascii_case(&f)) {
                    files.push(f);
                }
            }
            tx.update_stack(Some(&p.uuid), Some(&files), actor, None).map(|_| ())
        });
        if let Err(e) = res {
            applog::warn("proc", &format!("growing a stack made mid-scan failed: {e}"));
        }
    }
}

/// Populate the store from a clustering result and return it read back, so the
/// scan's result carries stack uuids (mutations address stacks by uuid). Writes
/// capture times (from the scan's own frames — no extra I/O) and the draft
/// stacks, then reads via `read_stacks`. Falls back to the raw `decorated` if the
/// read-back is empty (persist failed). The flag is whether the stacks were
/// stored. Blocking; call off the UI thread.
///
/// Note: capture time here is the scan's mtime-based epoch, a fallback only.
/// `load_image` keeps the real EXIF time whenever the EXIF pass has stored one
/// (#165(a)); the scan used to overwrite it on every open, undoing #60.
fn persist_and_read(
    cat: &storylight_catalog::Catalog,
    path: &str,
    decorated: Vec<lib::Grouping>,
    attempted: &[String],
    incremental: bool,
) -> (Vec<lib::Grouping>, bool) {
    let captures: Vec<storylight_catalog::LoadedImage> = decorated
        .iter()
        .flat_map(|g| g.frames.iter())
        .map(|f| storylight_catalog::LoadedImage { path: f.path.clone(), captured_at: Some(f.epoch) })
        .collect();
    if let Err(e) = cat.load_images(&captures) {
        applog::warn("proc", &format!("persist capture times failed: {e}"));
    }
    // The mtimes go beside them: the capture time does not change when a file is
    // edited, the mtime does, and the UI versions thumbnails by it (#99).
    let mtimes: Vec<(String, i64)> =
        decorated.iter().flat_map(|g| g.frames.iter()).filter(|f| f.mtime != 0).map(|f| (f.path.clone(), f.mtime)).collect();
    if let Err(e) = cat.set_mtimes(&mtimes) {
        applog::warn("proc", &format!("persist mtimes failed: {e}"));
    }
    let stored = persist_draft_stacks(cat, path, &decorated, attempted, incremental);
    let groupings = match shown_stacks(cat, path) {
        Ok(g) if !g.is_empty() => g,
        _ => decorated,
    };
    (groupings, stored)
}

/// A display `Frame` for one image, resolved from its filename alone. The path
/// is the collection folder + filename (always resolvable — a stack member need
/// not have a `photos` row yet); `captured_at` is optional. `size`/`phash` are
/// clustering inputs, not display data, so they're left empty here.
fn frame_of(collection_path: &str, filename: &str, captured_at: Option<i64>, mtime: Option<i64>) -> lib::Frame {
    use chrono::TimeZone;
    let captured = captured_at
        .and_then(|s| chrono::Local.timestamp_opt(s, 0).single())
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    lib::Frame {
        path: storylight_catalog::canon(&format!("{collection_path}/{filename}")),
        filename: filename.to_string(),
        captured,
        epoch: captured_at.unwrap_or(0),
        mtime: mtime.unwrap_or(0),
        size: 0,
        phash: String::new(),
        raw: ing::is_raw_path(Path::new(filename)),
        ev: None,
        iso: None,
        unreadable: false,
    }
}

/// The order a collection's groupings are shown in: the ones the user placed,
/// by position; then the ones never placed, by capture time (JW, 2026-08-22:
/// new stacks "get appended" and never reshuffle the placed ones, so with
/// nothing placed this is plain capture order); then the photos grouping
/// hasn't handled yet (no entry), by capture time, at the end (JW, 2026-08-29).
fn arrange(
    mut groupings: Vec<lib::Grouping>,
    positions: &[(storylight_catalog::Element, Option<i64>)],
    entered: &std::collections::HashSet<String>,
) -> Vec<lib::Grouping> {
    use storylight_catalog::Element;
    groupings.sort_by(|a, b| a.start.cmp(&b.start));
    let pos_of: std::collections::HashMap<Element, i64> = positions
        .iter()
        .filter_map(|(el, p)| {
            let el = match el {
                Element::Photo(f) => Element::Photo(f.to_ascii_lowercase()),
                other => other.clone(),
            };
            p.map(|p| (el, p))
        })
        .collect();
    let element = |g: &lib::Grouping| match (&g.uuid, g.frames.as_slice()) {
        (Some(u), _) => Some(Element::Stack(u.clone())),
        (None, [f]) => Some(Element::Photo(f.filename.to_ascii_lowercase())),
        _ => None,
    };
    let mut placed: Vec<(i64, lib::Grouping)> = Vec::new();
    let mut unplaced = Vec::new();
    let mut ungrouped = Vec::new();
    for g in groupings {
        match element(&g) {
            Some(el) if pos_of.contains_key(&el) => placed.push((pos_of[&el], g)),
            Some(Element::Photo(f)) if !entered.contains(&f) => ungrouped.push(g),
            _ => unplaced.push(g),
        }
    }
    placed.sort_by_key(|(p, _)| *p);
    placed.into_iter().map(|(_, g)| g).chain(unplaced).chain(ungrouped).collect()
}

/// Rebuild a collection's groupings from persisted state — **no clustering**.
/// Stored stacks (draft + kept) plus any unstacked image as a singleton. Empty when
/// the collection has never been scanned. Current names are re-applied so a
/// rename made since the last scan shows. Shared by `library_open` (the fast
/// open path) and the scan (which returns this so its result carries uuids).
pub(crate) fn read_stacks(cat: &storylight_catalog::Catalog, path: &str) -> Result<Vec<lib::Grouping>, String> {
    stacks_without(cat, path, &Default::default())
}

/// [`read_stacks`] as it is shown: without the photos whose files have gone from the folder (#1157). The stored stacks keep them.
pub(crate) fn shown_stacks(cat: &storylight_catalog::Catalog, path: &str) -> Result<Vec<lib::Grouping>, String> {
    stacks_without(cat, path, &crate::missing::in_dir(cat, path))
}

fn stacks_without(cat: &storylight_catalog::Catalog, path: &str, gone: &std::collections::HashSet<String>) -> Result<Vec<lib::Grouping>, String> {
    let stacks = cat.stacks_of(path).map_err(err)?;
    if stacks.is_empty() && cat.entered_files(path).map_err(err)?.is_empty() {
        return Ok(vec![]);
    }
    let imgs = cat.images_of(path).map_err(err)?;
    // Stack members are stored original-case; photos.filename is lowercased. Key
    // capture times case-insensitively so a member always finds its time.
    let cap_by: std::collections::HashMap<String, (Option<i64>, Option<i64>)> =
        imgs.iter().map(|i| (i.filename.to_ascii_lowercase(), (i.captured_at, i.mtime))).collect();

    let mut out: Vec<lib::Grouping> = Vec::new();
    let mut stacked: std::collections::HashSet<String> = std::collections::HashSet::new();
    for p in &stacks {
        // Resolve every member from its filename — never drop one for lacking a
        // photos row (that was the "150 stacks became 883 singletons" bug).
        let frames: Vec<lib::Frame> = p
            .files
            .iter()
            .filter(|fname| !gone.contains(&fname.to_lowercase()))
            .map(|fname| {
                let lower = fname.to_ascii_lowercase();
                stacked.insert(lower.clone());
                let (captured_at, mtime) = cap_by.get(&lower).copied().unwrap_or_default();
                frame_of(path, fname, captured_at, mtime)
            })
            .collect();
        if frames.is_empty() {
            continue;
        }
        if let Some(g) =
            lib::grouping_from_stored(path, frames, p.name.clone(), !p.draft, Some(p.uuid.clone()))
        {
            out.push(g);
        }
    }
    // An image in no stack is unstacked — still in the collection, shown as a
    // singleton stack rather than dropped.
    let loose = loose_names(cat, path, imgs.iter().map(|i| i.filename.to_lowercase()).filter(|f| !stacked.contains(f)).collect())?;
    for img in &imgs {
        if !stacked.contains(&img.filename.to_ascii_lowercase()) && !gone.contains(&img.filename.to_lowercase()) {
            if let Some(g) = lib::grouping_from_stored(
                path,
                vec![frame_of(path, &img.filename, img.captured_at, img.mtime)],
                loose.get(&img.filename.to_lowercase()).cloned(),
                false,
                None,
            ) {
                out.push(g);
            }
        }
    }
    let positions = cat.positions_of(path).map_err(err)?;
    let entered = cat.entered_files(path).map_err(err)?;
    // Splits, merges and stacks' names are all in the stored stacks (a rename writes the stack's own name), so nothing is
    // re-applied to them by file: a name stored under a photo's key (`names`, keyed folder|first file) followed that photo to
    // wherever it went, onto a loose photo or another stack (#309). A loose photo's own name is read by [`loose_names`].
    Ok(arrange(out, &positions, &entered))
}

/// The names of the loose photos among `files` (lower case) in the collection `path` (#1162): each photo's own name, else a row
/// an older build wrote under the plain `folder|file` key, only where the history shows it was written for a loose photo (the
/// same key named a stack too, and that name is not the photo's: #309). The history is read only when such a row is there.
fn loose_names(
    cat: &storylight_catalog::Catalog,
    path: &str,
    files: std::collections::HashSet<String>,
) -> Result<std::collections::HashMap<String, String>, String> {
    let mut out = std::collections::HashMap::new();
    let mut old: std::collections::HashMap<String, (String, String)> = Default::default(); // plain key -> (file, name)
    let prefix = format!("{}|", ing::pathkey::canon(path));
    for (key, name) in cat.names(SCOPE).map_err(err)? {
        let Some(rest) = key.strip_prefix(&prefix) else { continue };
        match rest.strip_prefix(crate::commands::name::LOOSE) {
            Some(file) if files.contains(&file.to_lowercase()) => {
                out.insert(file.to_lowercase(), name);
            }
            None if files.contains(&rest.to_lowercase()) => {
                old.insert(key.clone(), (rest.to_lowercase(), name));
            }
            _ => {}
        }
    }
    old.retain(|_, (file, _)| !out.contains_key(file));
    if old.is_empty() {
        return Ok(out);
    }
    for step in cat.history_naming(crate::commands::history::LIBRARY).map_err(err)? {
        for op in step.flat() {
            let storylight_catalog::Op::SetName { key, stack, .. } = op else { continue };
            // the newest step that named the key decides
            if let Some((file, name)) = old.remove(key) {
                if stack.is_none() {
                    out.insert(file, name);
                }
            }
        }
    }
    Ok(out)
}

/// Open a collection from persisted state (the fast path). Empty vec when it has
/// never been scanned — the caller then falls back to a scan.
#[tauri::command(async)]
pub fn library_open(
    cat: tauri::State<'_, CatalogState>,
    path: String,
) -> Result<Vec<lib::Grouping>, String> {
    open_stacks(&cat.0, &path)
}

/// What `library_open` answers: the stored stacks, read as they are. It seeds nothing: a read after an undo, a
/// recycle or a stack fact must not wait for every `.xmp` of the folder (#256). The first open of a collection asks
/// for the seed itself, after the stacks are painted (`library_seed_sidecars`).
pub(crate) fn open_stacks(cat: &storylight_catalog::Catalog, path: &str) -> Result<Vec<lib::Grouping>, String> {
    let stacks = shown_stacks(cat, path)?;
    // The photos of a collection that is opened get their content keys in the background, so most exist before anyone asks (#50).
    for g in &stacks {
        for f in &g.frames {
            storylight_ingest::contentkey::queue(std::path::Path::new(&f.path));
        }
    }
    Ok(stacks)
}

/// The grouping parameters (the Similarity slider's value) chosen for a collection, or the defaults when none was (#304).
pub(crate) fn stacking_params_of(cat: &storylight_catalog::Catalog, path: &str) -> lib::StackingParams {
    match cat.stacking_params_get(path) {
        Ok(Some((max_distance, gap_secs))) => lib::StackingParams { gap_secs, max_distance },
        _ => lib::StackingParams::default(),
    }
}

/// What the Similarity slider shows when a collection is opened: the value chosen for it, or the default.
#[tauri::command(async)]
pub fn library_stacking_params(cat: tauri::State<'_, CatalogState>, path: String) -> lib::StackingParams {
    stacking_params_of(&cat.0, &path)
}

/// The first open's seed of flags, edits and captions from the folder's `.xmp` sidecars, run after the stacks
/// are on screen. The flags it changed go out as a `photo.flag.changed` fact like any other.
#[tauri::command(async)]
pub fn library_seed_sidecars(cat: tauri::State<'_, CatalogState>, path: String) {
    seed_sidecars(&cat.0, &path);
}

// A stack-membership edit is a message now: the `stack.set` request, received
// by `commands::stack` (which records it for undo and replies with the new
// stack-state — still a cheap `read_stacks`, no clustering; the #43 fix).

/// Read one collection and cluster it into groupings, applying any stored
/// names, merges and splits.
#[tauri::command]
pub async fn library_scan(
    cat: tauri::State<'_, CatalogState>,
    path: String,
    params: Option<lib::StackingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let cat = cat.0.clone();
    crate::tasks::blocking(move || scan_now(&cat, &path, params)).await
}

/// The synchronous full scan behind `library_scan`, callable without a Tauri
/// handle (the `stack.reset` receiver re-clusters with it).
pub(crate) fn scan_now(
    cat: &storylight_catalog::Catalog,
    path: &str,
    params: Option<lib::StackingParams>,
) -> Result<Vec<lib::Grouping>, String> {
    let path = path.to_string();
    // A collection on a drive that is not there is not scanned: the stored stacks are what it has, and nothing is written (#870).
    if crate::reach::is_offline(cat, &path) {
        return open_stacks(cat, &path);
    }
    // A scan of this folder in flight owns its grouping: this re-cluster goes after it, not over it (#168).
    crate::stacking::wait_idle(&path);
    seed_sidecars(cat, &path);
    let name = crate::applog::base(&path).to_string();
    // The synchronous scan path (new-collection / reset) announces itself on the
    // bus like the streaming one, so both are visible; no scanId here (this path
    // has no generation token — it doesn't stream partials to suppress).
    crate::bus_bridge::publish("scan/start", serde_json::json!({ "path": path, "name": name }));
    let deco = fetch_decoration(cat, &path)?;
    // Listed before the scan, as in scan_job.
    let attempted = media_files(cat, &path, &deco.excluded);
    let groupings = match lib::scan_collection(&path, params.unwrap_or_default()) {
        Ok(g) => g,
        Err(e) => {
            let e = err(e);
            crate::bus_bridge::publish(
                "scan/failed",
                serde_json::json!({ "path": path, "name": name, "error": e }),
            );
            return Err(e);
        }
    };
    let decorated = apply_stored(groupings, &path, &deco);
    let (result, _stored) = persist_and_read(cat, &path, decorated, &attempted, false);
    let result = after_carry(cat, &path, result); // #1157: this scan may have found where moved photos went
    crate::bus_bridge::publish(
        "scan/done",
        serde_json::json!({ "path": path, "name": name, "stacks": result.len() }),
    );
    Ok(result)
}

/// Carry what moved photos keep (#1157), and read the stacks again when that changed anything here. Blocking.
fn after_carry(cat: &storylight_catalog::Catalog, path: &str, read: Vec<lib::Grouping>) -> Vec<lib::Grouping> {
    if crate::carry::run(cat).kept == 0 {
        return read;
    }
    shown_stacks(cat, path).unwrap_or(read)
}

/// One grouping job for `path`, run by the owner (`crate::stacking`) as job number `job` (#168). Off the UI thread, on the
/// dedicated index pool, and it reports through the `grouping/*` facts (see `crate::stacking`):
///
/// - `stacking/progress` at ~12 fps for the bar (replaceable per folder in the bridge);
/// - `stacking/partial` every ~1.2 s with the clusters formed *so far* (a whole snapshot), so the user can start culling the first
///   stacks while the rest of a 1300-frame import is still being fingerprinted;
/// - a registered task in the tasks registry, visible in the tasks button.
///
/// A screen that has moved on does not stop it: the scan runs to completion and banks the fingerprint cache.
pub(crate) async fn scan_job(
    cat: Arc<storylight_catalog::Catalog>,
    path: String,
    params: Option<lib::StackingParams>,
    job: u64,
) -> Result<Vec<lib::Grouping>, String> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

    // On a drive that is not there there is nothing to read: the stored stacks, no scan events, no writes (#870)
    if crate::reach::is_offline(&cat, &path) {
        return open_stacks(&cat, &path);
    }

    // No sidecar seed here: the UI always calls `library_open` first, which has
    // just seeded this folder, and a second pass re-parsed every .xmp on every
    // open (#165). The "Reading Lightroom sidecars" label (#113) is set by the
    // UI around `library_open` now; the "stacking" phase below restores the
    // determinate bar.
    // Names/merges/splits/stacks ARE editable mid-scan (the partial UI is
    // deliberately fully interactive), so decoration is re-fetched for every
    // partial tick and for the final result — not snapshotted once — or a
    // mid-scan rename/merge/stack visibly reverts at the next repaint.
    let deco = Arc::new(fetch_decoration(&cat, &path)?);
    // Incremental cluster (listed before the bar's total is known, which counts only what this scan will handle, #308): images grouping has already handled (in a stack, or
    // loose in the collection) are left alone; only the ungrouped are
    // fingerprinted and clustered. On a first visit nothing has an entry, so
    // this clusters everything; when new files were added it groups just those.
    let stacked: std::collections::HashSet<String> = cat.entered_files(&path).unwrap_or_default();
    // The stacks that exist now; one the user makes during the scan may grow.
    let stacks_before: std::collections::HashSet<String> =
        cat.stacks_of(&path).map(|v| v.into_iter().map(|p| p.uuid).collect()).unwrap_or_default();
    // What this scan will handle, listed now: see persist_draft_stacks.
    let mut skip = stacked.clone();
    skip.extend(deco.excluded.iter().cloned()); // removed from Storylight (#859): not a file this scan handles
    let attempted = media_files(&cat, &path, &skip);

    let cat_for_ticker = cat.clone();
    // The bar, the estimate and the per-frame cost are measured against the frames this scan fingerprints, not the whole
    // folder: adding 20 photos to a grouped 4,000-photo folder is a 20-frame scan (#308).
    let total = attempted.len();
    crate::bus_bridge::publish("stacking/phase", serde_json::json!({ "path": path, "job": job, "phase": "stacking", "total": total }));
    let name = crate::applog::base(&path).to_string();
    let t0 = std::time::Instant::now();
    crate::applog::proc(&format!("grouping scan START: {name} ({total} frames)"));
    // Announce the scan on the bus (design §3, "everything is a message"). These
    // are lifecycle transitions — start / paused / resumed / done / failed — not
    // the ~12 fps progress firehose, which is `stacking/progress` (replaceable per folder in the bridge).
    crate::bus_bridge::publish(
        "scan/start",
        serde_json::json!({ "path": path, "name": name, "total": total, "job": job }),
    );
    let active = crate::tasks::Active::start(&crate::tasks::Spec {
        kind: "stacking",
        label: format!("Stacking {name}"),
        resource: crate::tasks::Resource::IndexCpu,
        class: crate::tasks::Class::Chore,
        total,
        writes_disk: true,
    });
    // The concurrent ticker thread (below) only needs the id to report progress;
    // the handle stays here so its finish/fail — or its Drop, if this scan panics
    // — records the one terminal outcome.
    let task = active.id();

    let counter = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let buf = Arc::new(lib::ScanBuffer::default());
    let params = params.unwrap_or_default();

    // Pause/resume arrives on the bus: an action in this collection publishes
    // `control/pause`, and this subscription flips `paused`, which the
    // fingerprint workers read and park on and the ticker reads to stop
    // repainting. It filters for its own collection; holding the `Subscription`
    // in this fn's scope means it unsubscribes automatically when the scan
    // returns — no mailbox map to register in or clean up.
    let paused = Arc::new(AtomicBool::new(false));
    let _pause_sub = {
        let paused = paused.clone();
        let my_key = pathkey_of(&path);
        storylight_bus::bus().subscribe(storylight_bus::Filter::exact(TOPIC_PAUSE), move |m| {
            let mpath = m.payload.get("path").and_then(|v| v.as_str()).unwrap_or("");
            if pathkey_of(mpath) != my_key {
                return;
            }
            let want = m.payload.get("paused").and_then(|v| v.as_bool()).unwrap_or(false);
            // Edge-triggered: announce the transition only when it actually
            // changes, so a repeated pause doesn't spam scan/paused.
            // The queue keeps this collection's fingerprints back, or lets them go on.
            crate::work::hold_collection(mpath, want);
            if paused.swap(want, Relaxed) != want {
                crate::bus_bridge::publish(
                    if want { "scan/paused" } else { "scan/resumed" },
                    serde_json::json!({ "path": mpath, "job": job }),
                );
            }
        })
    };

    // The ticker: paced progress events, plus periodic partial clustering so
    // stacks appear on screen while the scan is still running. Clustering a
    // snapshot is pure distance math — cheap enough to redo every tick.
    {
        let (c, d) = (counter.clone(), done.clone());
        let (buf, tick_path, tick_params) = (buf.clone(), path.clone(), params.clone());
        let tick_cat = cat_for_ticker;
        let tick_paused = paused.clone();
        let _ = crate::spawn::spawn_named("stacking-ticker", crate::spawn::Kind::Place(crate::spawn::Place::ThisCollection), crate::spawn::Prio::Normal, move || {
            let started = std::time::Instant::now();
            let mut last_partial = std::time::Instant::now();
            let mut last_frames = 0usize;
            let mut last_alive = std::time::Instant::now();
            crate::bus_bridge::publish("stacking/progress", serde_json::json!({ "path": tick_path, "job": job, "done": 0usize, "total": total }));
            while !d.load(Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(80));
                // The heartbeat (#168): a screen that hears nothing from the job for a while asks whether it is alive. Sent
                // while paused too: a pause is not a stall.
                if last_alive.elapsed() >= crate::stacking::ALIVE_EVERY {
                    last_alive = std::time::Instant::now();
                    crate::bus_bridge::publish("stacking/alive", serde_json::json!({ "path": tick_path, "job": job, "done": c.load(Relaxed), "total": total }));
                }
                // Paused for a user action (the `control/pause` subscription flips
                // this): emit nothing — no progress, no partial — so the scan
                // never repaints over what the user is doing. The fingerprint
                // workers are parked on the same signal.
                if tick_paused.load(Relaxed) {
                    continue;
                }
                let n = c.load(Relaxed);
                crate::bus_bridge::publish("stacking/progress", serde_json::json!({ "path": tick_path, "job": job, "done": n, "total": total }));
                crate::tasks::progress(task, n);

                // Partial delivery, adaptively: a scan that will finish in a
                // couple of seconds shouldn't flash intermediate states — but a
                // slow one (fresh import, cold thumbnails) should start showing
                // stacks almost immediately. Estimate the remainder from the
                // pace so far; stream only when it's worth it. First partial can
                // land as early as ~400ms, then ~1.2s apart.
                let due_ms = if last_frames == 0 { 400 } else { 1200 };
                if last_partial.elapsed().as_millis() >= due_ms {
                    let frames_now = buf.len();
                    let elapsed = started.elapsed().as_millis() as f64;
                    let est_remaining_ms = if n > 0 {
                        elapsed / n as f64 * (total.saturating_sub(n)) as f64
                    } else {
                        f64::INFINITY
                    };
                    if frames_now > last_frames && frames_now >= 4 && est_remaining_ms > 2500.0 {
                        last_frames = frames_now;
                        last_partial = std::time::Instant::now();
                        let partial = buf.cluster(&tick_path, &tick_params);
                        if !partial.is_empty() {
                            // Re-fetched fresh, not the pre-scan snapshot: a
                            // rename/merge/stack made while partials are
                            // streaming must show up at the next tick.
                            let fresh_deco = fetch_decoration(&tick_cat, &tick_path)
                                .unwrap_or_else(|_| Decoration::default());
                            let decorated = apply_stored(partial, &tick_path, &fresh_deco);
                            // The same snapshot as a fact, by folder: a whole picture of the stacks so far, never a delta.
                            crate::bus_bridge::publish(
                                "stacking/partial",
                                serde_json::json!({ "path": tick_path, "job": job, "groupings": decorated, "done": frames_now, "total": total }),
                            );
                        }
                    }
                }
            }
            crate::bus_bridge::publish("stacking/progress", serde_json::json!({ "path": tick_path, "job": job, "done": total, "total": total }));
        });
    }

    let scan_path = path.clone();
    let counter2 = counter.clone();
    let buf2 = buf.clone();
    let scan_params = params.clone();
    // The scan is a job per frame on the work queue (#45 Phase C): the fingerprints
    // stream into `buf` (the ticker above clusters them for the partial stacks), and
    // this waits for the last one. The final clustering is `scan_collection_into`'s
    // own last step.
    let known = cat.clone();
    let scanned = tauri::async_runtime::spawn_blocking(move || {
        if !std::path::Path::new(&scan_path).is_dir() {
            anyhow::bail!("collection folder is missing: {scan_path}");
        }
        // In the order the photos were shot (#225), by the capture times the catalog
        // already holds: the first partial stacks then hold the first frames.
        let stored: std::collections::HashMap<String, i64> =
            known.images_of(&scan_path).unwrap_or_default().into_iter().filter_map(|i| i.captured_at.map(|t| (i.path, t))).collect();
        let files = crate::work::capture_order(lib::scan_files(&scan_path, &stacked), &stored);
        Ok((scan_path, files))
    })
    .await
    .map_err(err)
    .and_then(|r: anyhow::Result<(String, Vec<PathBuf>)>| r.map_err(err));
    let scanned = match scanned {
        Ok((scan_path, files)) => {
            let rx = crate::work::start_scan(&scan_path, &files, buf2.clone(), counter2.clone(), task);
            let _ = rx.await;
            Ok(buf2.cluster(&scan_path, &scan_params))
        }
        Err(e) => Err(e),
    };
    done.store(true, Relaxed);
    // The scan is over; `_pause_sub` unsubscribes when this fn returns (RAII) —
    // no mailbox to retire.
    let fingerprint_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let groupings = match scanned {
        Ok(g) => g,
        Err(e) => {
            active.fail(&e);
            crate::bus_bridge::publish(
                "scan/failed",
                serde_json::json!({ "path": path, "name": name, "error": e, "job": job }),
            );
            return Err(e);
        }
    };
    // Re-fetch: the initial `deco` may be a scan's worth of edits stale by
    // now (a rename/merge/stack made while this scan ran must show up here,
    // not revert).
    let final_deco = fetch_decoration(&cat, &path).unwrap_or_else(|_| (*deco).clone());
    let clusters: Vec<Vec<String>> =
        groupings.iter().map(|g| g.frames.iter().map(|f| f.filename.clone()).collect()).collect();
    let decorated = apply_stored(groupings, &path, &final_deco);
    // Subject continuity (#1031): neighbouring stacks that hold the same subject join, before anything is saved or announced, so the page never sees the split
    // version and then the joined one. Only stacks the clustering alone made take part.
    let (decorated, subject_merge) = {
        let (names, merges, splits) = (&final_deco.names, &final_deco.merges, &final_deco.splits);
        let mergeable = |g: &lib::Grouping| {
            !g.is_stack
                && g.name.is_none()
                && !names.contains_key(&g.key)
                && !merges.iter().any(|set| set.contains(&g.key))
                && !splits.iter().any(|(k, f)| *k == g.key || *f == g.anchor_file)
        };
        lib::subject_merge::merge(&path, decorated, &buf.signatures(), mergeable, lib::subject_merge::stored_boxes)
    };
    if subject_merge.joined > 0 || !subject_merge.to_measure.is_empty() {
        crate::applog::proc(&format!("subject merge: {name}: {} stacks joined, {} frames without subject boxes", subject_merge.joined, subject_merge.to_measure.len()));
    }

    // Per-frame cost distinguishes a cold first pass (real raw decodes, tens of
    // ms/frame) from a warm re-open off the fingerprint cache (sub-ms). The perf
    // WARN fires when the average frame is expensive, which is our signal that
    // this run actually decoded rather than hitting cache.
    let per_frame = if total > 0 { fingerprint_ms / total as f64 } else { 0.0 };
    crate::applog::proc(&format!(
        "grouping scan DONE: {name} — {total} frames → {} groupings in {:.0} ms ({:.1} ms/frame)",
        decorated.len(),
        fingerprint_ms,
        per_frame
    ));
    crate::applog::perf(
        &format!("grouping fingerprint {name} ({total} frames)"),
        per_frame,
        40.0,
    );
    active.finish(&format!(
        "{} groupings from {total} frames in {:.1} s",
        decorated.len(),
        fingerprint_ms / 1000.0
    ));
    // Populate the store and return it read back, so the result carries stack
    // uuids for later mutations. On a blocking thread (it writes the catalog).
    let cat_p = cat.clone();
    let path_p = path.clone();
    let final_result = match tauri::async_runtime::spawn_blocking(move || {
        grow_stacks_made_mid_scan(&cat_p, &path_p, &stacks_before, &clusters);
        let result = persist_and_read(&cat_p, &path_p, decorated, &attempted, true).0;
        after_carry(&cat_p, &path_p, result)
    })
    .await
    {
        Ok(r) => r,
        Err(e) => {
            // the piles were not saved: the scan did not finish (#308)
            crate::bus_bridge::publish("scan/failed", serde_json::json!({ "path": path, "name": name, "error": e.to_string(), "job": job }));
            return Err(err(e));
        }
    };
    // Frames whose subject boxes are not stored are measured at the lowest priority, and the merge is worked out again when the last one is in (#1031).
    if !subject_merge.to_measure.is_empty() {
        let (cat_m, path_m) = (cat.clone(), path.clone());
        let files: Vec<PathBuf> = subject_merge.to_measure.iter().map(PathBuf::from).collect();
        crate::work::start_subject_merge(&path, &files, Box::new(move || {
            late_subject_merge(&cat_m, &path_m);
            subject_merge_mark(&cat_m, &path_m);
        }));
    } else {
        subject_merge_mark(&cat, &path); // every box was stored: the scan did what the later pass would
    }
    // Announced after the piles are saved, with the saved count: a listener that re-reads on scan/done sees them (#308).
    crate::bus_bridge::publish(
        "scan/done",
        serde_json::json!({
            "path": path,
            "name": name,
            "stacks": final_result.len(),
            "total": total,
            "elapsedMs": fingerprint_ms,
            "job": job,
        }),
    );
    // the event log (#818): the stacks are saved and confirmed, this long after the scan began
    crate::page_events::event_in(
        &path,
        crate::applog::Event::new("stacks.confirmed").ms(t0.elapsed().as_secs_f64() * 1000.0).n(final_result.len() as u64).extra(serde_json::json!({ "frames": total })),
    );
    Ok(final_result)
}

/// The later pass of the subject merge (#1031): the boxes the scan lacked are stored now, so work the merge out again over the STORED stacks and join what joins. Only
/// draft, unnamed stacks the user has not touched take part (a kept, named, manual, split or user-merged one never does), and the write re-checks every stack inside its
/// transaction ([`storylight_catalog::Catalog::merge_draft_stacks`]): anything that changed since the merge was worked out drops that merge. Announces the new stacks as
/// a whole snapshot, `stacking/merged`, when it joined any. Blocking, on a worker. Returns how many merges it made and the frames whose boxes are still not stored.
pub(crate) fn late_subject_merge(cat: &storylight_catalog::Catalog, path: &str) -> (usize, Vec<String>) {
    let (Ok(groupings), Ok(deco)) = (read_stacks(cat, path), fetch_decoration(cat, path)) else { return (0, Vec::new()) };
    let (names, merges, splits) = (&deco.names, &deco.merges, &deco.splits);
    let mergeable = |g: &lib::Grouping| {
        g.uuid.is_some()
            && !g.is_stack
            && g.name.is_none()
            && !names.contains_key(&g.key)
            && !merges.iter().any(|set| set.contains(&g.key))
            && !splits.iter().any(|(k, f)| *k == g.key || *f == g.anchor_file)
    };
    let paths: Vec<String> = groupings.iter().flat_map(|g| g.frames.iter().map(|f| f.path.clone())).collect();
    // Only ever called on a background thread: a sl-work worker (the subject merge's last job) or the open pass's own thread; never the command lane
    // or a window thread. Waits (at most ROOM_WAIT_CAP) while the processor budget is full, so the batch starts when there is room (#983 S3).
    crate::tasks::wait_for_room("late subject merge", storylight_library::work::on_worker()); // a sl-work worker counts its own job already
    let sigs = lib::signatures_of(&paths);
    let found = lib::subject_merge::find(&groupings, &sigs, mergeable, lib::subject_merge::stored_boxes);
    if found.joins.is_empty() {
        return (0, found.to_measure);
    }
    let plan: Vec<storylight_catalog::DraftMerge> = found
        .joins
        .iter()
        .map(|j| {
            let mut frames: Vec<&lib::Frame> = j.iter().flat_map(|&k| groupings[k].frames.iter()).collect();
            frames.sort_by(|a, b| (a.epoch, &a.filename).cmp(&(b.epoch, &b.filename)));
            storylight_catalog::DraftMerge {
                stacks: j.iter().map(|&k| (groupings[k].uuid.clone().unwrap_or_default(), groupings[k].frames.iter().map(|f| f.filename.clone()).collect())).collect(),
                files: frames.iter().map(|f| f.filename.clone()).collect(),
            }
        })
        .collect();
    let t = std::time::Instant::now();
    let made = match cat.merge_draft_stacks(&plan) {
        Ok(n) => n,
        Err(e) => {
            applog::warn("proc", &format!("subject merge write failed: {e}"));
            return (0, found.to_measure);
        }
    };
    applog::proc(&format!("subject merge (later): {}: {} of {} joins written in {:.1} ms", applog::base(path), made, plan.len(), t.elapsed().as_secs_f64() * 1000.0));
    if made > 0 {
        if let Ok(now) = shown_stacks(cat, path) {
            crate::bus_bridge::publish("stacking/merged", serde_json::json!({ "path": path, "merged": made, "groupings": now }));
        }
    }
    (made, found.to_measure)
}

/// The meta key that says the later pass has been run on `path` with the current rule ([`lib::subject_merge::RULE_VERSION`]).
fn merge_mark_key(path: &str) -> String {
    format!("subject_merge:{}", pathkey_of(path))
}

/// Whether the later pass is still due for `path`: it has not been run on it with this version of the rule.
pub(crate) fn subject_merge_due(cat: &storylight_catalog::Catalog, path: &str) -> bool {
    cat.meta_get(&merge_mark_key(path)).ok().flatten().as_deref() != Some(lib::subject_merge::RULE_VERSION.to_string().as_str())
}

fn subject_merge_mark(cat: &storylight_catalog::Catalog, path: &str) {
    if let Err(e) = cat.meta_set(&merge_mark_key(path), &lib::subject_merge::RULE_VERSION.to_string()) {
        applog::warn("proc", &format!("subject merge mark not stored: {e}"));
    }
}

/// Collections whose later pass is running now, so a second open does not start a second.
static MERGE_ON_OPEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// A collection that is already grouped is looked at ONCE per version of the rule (#1031, Tech Lead 4164): when it is opened and its mark is not the current version,
/// the later pass runs over its stored stacks (frames still lacking boxes are measured at the bottom order first), and the mark is stored when it has run. The same
/// limits as after a scan: a join is one short write that re-checks the stacks, the page holds the result while a stack is open. Returns at once; the work is on a thread.
pub(crate) fn subject_merge_on_open(cat: Arc<storylight_catalog::Catalog>, path: String) {
    // Nothing here touches the disk: this runs inside the open's `completed` check, and on a sleeping network share a folder check waits for the system's timeout. The
    // offline check is the thread's first step.
    if !subject_merge_due(&cat, &path) {
        return;
    }
    let key = pathkey_of(&path);
    {
        let mut running = MERGE_ON_OPEN.lock().unwrap_or_else(|e| e.into_inner());
        if running.contains(&key) {
            return;
        }
        running.push(key.clone());
    }
    let release = {
        let key = key.clone();
        move || MERGE_ON_OPEN.lock().unwrap_or_else(|e| e.into_inner()).retain(|k| *k != key)
    };
    let started = crate::spawn::spawn_named("subject-merge-open", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, {
        let (cat, path, release) = (cat.clone(), path.clone(), release.clone());
        move || {
            let offline = crate::reach::is_offline(&cat, &path);
            open_pass(cat, path, offline, release);
        }
    });
    if started.is_err() {
        release();
    }
}

/// The later pass of one open, on its thread. A collection that is offline is let go without a mark (its next open, with the drive there, does it). Otherwise the pass
/// runs over the stored stacks, frames lacking boxes are measured first, and the mark is stored when it has run.
fn open_pass(cat: Arc<storylight_catalog::Catalog>, path: String, offline: bool, release: impl Fn() + Send + Clone + 'static) {
    if offline {
        release();
        return;
    }
    let (_, to_measure) = late_subject_merge(&cat, &path);
    if to_measure.is_empty() {
        subject_merge_mark(&cat, &path);
        release();
        return;
    }
    let files: Vec<PathBuf> = to_measure.iter().map(PathBuf::from).collect();
    let (cat2, path2) = (cat.clone(), path.clone());
    crate::work::start_subject_merge(&path, &files, Box::new(move || {
        late_subject_merge(&cat2, &path2);
        subject_merge_mark(&cat2, &path2);
        release();
    }));
}

/// The stored stacks, when grouping is complete for `path`: every media file in
/// the folder has an entry (in a stack, or loose). None means scan. A new or
/// renamed file has no entry; so does a photo whose mid-scan stack was undone,
/// so neither stays ungrouped. A dissolved or dragged-out photo is loose, so it
/// stays put. Blocking.
pub(crate) fn completed_stacking(cat: &storylight_catalog::Catalog, path: &str) -> Option<Vec<lib::Grouping>> {
    let stacks = read_stacks(cat, path).ok().filter(|g| !g.is_empty())?;
    let placed = cat.entered_files(path).ok()?;
    let removed = cat.excluded_files(path).ok()?; // removed from Storylight (#859): still files, never placed, never waited for
    let all_placed = crate::missing::list_media(cat, path)?.iter().all(|f| {
        let name = f.to_ascii_lowercase();
        placed.contains(&name) || removed.contains(&name)
    });
    // read again after the listing: what has gone from the folder is left out (#1157)
    if !all_placed {
        None
    } else if crate::missing::in_dir(cat, path).is_empty() {
        Some(stacks)
    } else {
        shown_stacks(cat, path).ok()
    }
}

/// The media files directly under `dir`, by filename, leaving out those in
/// `skip` (lowercased names).
fn media_files(cat: &storylight_catalog::Catalog, dir: &str, skip: &std::collections::HashSet<String>) -> Vec<String> {
    // the listing the pass makes anyway also says which of the folder's photos have gone (#1157)
    let names = crate::missing::list_media(cat, dir).unwrap_or_default();
    names.into_iter().filter(|f| !skip.contains(&f.to_ascii_lowercase())).collect()
}

/// Cheap count of media files directly under a folder, for the progress total.
fn count_media(dir: &str) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
                .filter(|e| lib::is_media_path(&e.path()))
                .count()
        })
        .unwrap_or(0)
}

// Naming a grouping is a message now: the `stack.name.set` request, received by
// `commands::name` (which writes the names row and the stack's own name, and
// records both for undo).

// ---------------------------------------------------------------- pick/reject flags

/// All pick/reject flags for photos under a collection folder, keyed by
/// lowercased absolute path. `1` = pick, `-1` = reject.
#[tauri::command(async)]
pub fn library_flags(
    cat: tauri::State<'_, CatalogState>,
    dir: Option<String>,
    photo: Option<String>,
) -> Result<std::collections::BTreeMap<String, i8>, String> {
    cat.0.flags_under(&folder_for(dir, photo)?).map_err(err)
}

/// The folder a per-folder read is for: `dir` as given, or the folder a photo is in (`photo`), cut by the location module so the page never cuts a path
/// (#1070 A3).
pub fn folder_for(dir: Option<String>, photo: Option<String>) -> Result<String, String> {
    match (dir, photo) {
        (Some(d), _) => Ok(d),
        (None, Some(p)) => ing::location::File::parse(&p).map(|f| f.folder().key_keep_case()).map_err(|e| format!("{p}: {e}")),
        (None, None) => Err("dir or photo is required".into()),
    }
}

/// The colour labels of the photos under a collection folder, keyed like [`library_flags`], as the colour word
/// (#111). Only photos that have one are in it.
#[tauri::command(async)]
pub fn library_labels(
    cat: tauri::State<'_, CatalogState>,
    dir: Option<String>,
    photo: Option<String>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    cat.0.labels_under(&folder_for(dir, photo)?).map_err(err)
}

/// The five colour labels as the catalog has them: slot, colour word and the user's name for it (#665).
#[tauri::command(async)]
pub fn library_label_names(cat: tauri::State<'_, CatalogState>) -> Result<Vec<storylight_catalog::Label>, String> {
    cat.0.labels().map_err(err)
}

/// The hand scores of the photos under a collection folder, keyed like [`library_flags`], as the number (0 to 4.3, #710).
/// Only photos that have one are in it.
#[tauri::command(async)]
pub fn library_scores(
    cat: tauri::State<'_, CatalogState>,
    dir: Option<String>,
    photo: Option<String>,
) -> Result<std::collections::BTreeMap<String, f64>, String> {
    Ok(cat.0.scores_under(&folder_for(dir, photo)?).map_err(err)?.into_iter().map(|(p, h)| (p, f64::from(h) / 100.0)).collect())
}

/// The photos on a collection's shortlist (#839): the canonical paths of the photos under the folder that are on it.
#[tauri::command(async)]
pub fn library_shortlist(cat: tauri::State<'_, CatalogState>, dir: Option<String>, photo: Option<String>) -> Result<Vec<String>, String> {
    Ok(cat.0.shortlist_under(&folder_for(dir, photo)?).map_err(err)?.into_iter().collect())
}

/// Stored display-oriented dimensions for photos under a collection folder,
/// keyed by canonical path, as `[width, height]` (#141). The UI loads this
/// beside `library_flags` when a collection opens and uses it instead of
/// probing thumbnails for their aspect. Absent for anything the EXIF pass has
/// not reached; callers keep a fallback.
#[tauri::command(async)]
pub fn library_dims(
    cat: tauri::State<'_, CatalogState>,
    dir: String,
) -> Result<std::collections::BTreeMap<String, [u32; 2]>, String> {
    Ok(cat
        .0
        .dims_under(&dir)
        .map_err(err)?
        .into_iter()
        .map(|(p, (w, h))| (p, [w, h]))
        .collect())
}

/// The photos under a collection folder whose develop edit changes their SHAPE (#880): `[left, top, right, bottom, quarter turns]`
/// by canonical path (see `Catalog::crops_under`). Read beside `library_dims`; the cards' orientation icons combine the two, in one call
/// per collection instead of one `develop_peek` per photo.
#[tauri::command(async)]
pub fn library_crops(
    cat: tauri::State<'_, CatalogState>,
    dir: String,
) -> Result<std::collections::BTreeMap<String, [f32; 5]>, String> {
    cat.0.crops_under(&dir).map_err(err)
}

/// The exposure brackets among a collection's own photos, keyed by canonical
/// path (the same keys as [`library_dims`]): which frames are one HDR set, and
/// each one's role. Read from the EXIF the catalog already stores, so a photo
/// the EXIF pass has not reached is simply not in any bracket yet.
///
/// It parses every analysis record of the folder and reads one header per
/// derived DNG, so it runs as a job on the blocking pool, not on an async worker
/// (#527). An action, not a chore: the user is waiting for the badges.
#[tauri::command]
pub async fn library_brackets(
    cat: tauri::State<'_, CatalogState>,
    dir: String,
) -> Result<std::collections::BTreeMap<String, lib::brackets::BracketTag>, String> {
    let catalog = cat.0.clone();
    let label = crate::applog::base(&dir).to_string();
    crate::tasks::run_job(
        crate::tasks::Spec {
            kind: "brackets",
            label: format!("Brackets {label}"),
            resource: crate::tasks::Resource::Io,
            class: crate::tasks::Class::Action,
            total: 0,
            writes_disk: false,
        },
        move || brackets_of(&catalog, &dir),
    )
    .await
}

/// The body of [`library_brackets`]: the brackets among the photos under `dir`.
pub(crate) fn brackets_of(
    cat: &storylight_catalog::Catalog,
    dir: &str,
) -> anyhow::Result<std::collections::BTreeMap<String, lib::brackets::BracketTag>> {
    tags_of(cat, dir, |path| ing::capture::dng_pixels_readable(Path::new(path)).unwrap_or(false))
}

/// The bracket units among the photos directly in `dir` (#1113): canonical path to the unit's key, members only. The same members the page's tags
/// name ([`brackets_of`]): for acting on a unit and for listing its photos.
pub(crate) fn units_of(cat: &storylight_catalog::Catalog, dir: &str) -> anyhow::Result<Units> {
    Ok(members(brackets_of(cat, dir)?))
}

/// [`units_of`] from the catalog alone, for counts: no file is opened, so an offline drive is never woken. It differs from [`units_of`] only beside
/// a derived DNG (Lightroom's -HDR.dng) whose pixels can't be read.
pub(crate) fn units_stored(cat: &storylight_catalog::Catalog, dir: &str) -> anyhow::Result<Units> {
    Ok(members(tags_of(cat, dir, |_| true)?))
}

pub(crate) type Units = std::collections::HashMap<String, String>;

fn members(tags: std::collections::BTreeMap<String, lib::brackets::BracketTag>) -> Units {
    tags.into_iter().filter(|(_, t)| !t.unit.is_empty()).map(|(p, t)| (p, t.unit)).collect()
}

/// How many photos `paths` (canonical) are, as the person counts them: a unit's members are one.
pub(crate) fn photos_among<'a>(units: &std::collections::HashMap<String, String>, paths: impl IntoIterator<Item = &'a String>) -> usize {
    paths.into_iter().map(|p| units.get(p).unwrap_or(p)).collect::<std::collections::HashSet<_>>().len()
}

/// What a count of the catalog's rows for `dir` is over the count of its photos: take it off.
pub(crate) fn folded_in(cat: &storylight_catalog::Catalog, dir: &str) -> usize {
    let units = units_stored(cat, dir).unwrap_or_default();
    units.len() - photos_among(&units, units.keys())
}

/// The same for a folder listing: only the files that are there fold (a row whose file was deleted outside the app takes nothing off).
pub(crate) fn folded_among(units: &Units, files: &[lib::MediaEntry]) -> usize {
    let there: Vec<String> = files.iter().map(|f| ing::pathkey::canon(&ing::pathkey::from_path(&f.path))).filter(|p| units.contains_key(p)).collect();
    there.len() - photos_among(units, &there)
}

fn tags_of(
    cat: &storylight_catalog::Catalog,
    dir: &str,
    readable: impl Fn(&str) -> bool,
) -> anyhow::Result<std::collections::BTreeMap<String, lib::brackets::BracketTag>> {
    let prefix = ing::pathkey::dir_prefix(dir);
    let mut by_name = std::collections::HashMap::new();
    let mut shots = Vec::new();
    let gone = crate::missing::in_dir(cat, dir);
    for (path, exif) in cat.exif_under(dir)? {
        let Some(rest) = path.strip_prefix(prefix.as_str()) else { continue };
        if gone.contains(&rest.to_lowercase()) {
            continue;
        }
        let Ok(facts) = serde_json::from_str::<ing::capture::ExifFacts>(&exif) else {
            continue;
        };
        let Some(epoch) = facts.captured_at else { continue };
        by_name.insert(rest.to_string(), path.clone());
        // A derived DNG (Lightroom's -HDR.dng) is hidden only when its pixels
        // really cannot be read: its header says (a few bytes, no decode), and a
        // file that has no readable header counts as unreadable (JW, 2026-09-06).
        let unreadable = lib::brackets::is_derived_dng(rest) && !readable(&path);
        shots.push(lib::brackets::Shot {
            multi: facts.multi_exposure,
            ..lib::brackets::shot_of(rest, epoch, ing::is_raw_path(Path::new(rest)), lib::rawcheck::ev100(&facts), unreadable)
        });
    }
    Ok(lib::brackets::detect(&shots, lib::brackets::WINDOW_SECS, lib::brackets::MIN_SPAN_EV)
        .into_iter()
        // the unit is named by its Base's whole path here, so it is one key across folders and the page need not build it (#1113)
        .filter_map(|(name, mut tag)| {
            if !tag.unit.is_empty() {
                tag.unit = by_name.get(&tag.unit).cloned().unwrap_or(tag.unit);
            }
            by_name.get(&name).map(|p| (p.clone(), tag))
        })
        .collect())
}

/// The command palette's "elsewhere" search (#528): up to `limit` catalog hits
/// for `text` (collection names, stack names, filenames). One read of catalog
/// columns, never an analysis record; it runs as a job so a slow disk cannot hold
/// an async worker (CONTRIBUTING §6b). An action: the user is waiting for the rows.
#[tauri::command]
pub async fn library_search(
    cat: tauri::State<'_, CatalogState>,
    state: tauri::State<'_, crate::privacy::PrivacyState>,
    text: String,
    limit: usize,
) -> Result<Vec<crate::privacy::PrivacyHit>, String> {
    let catalog = cat.0.clone();
    let state = state.inner().clone();
    crate::tasks::run_job(
        crate::tasks::Spec {
            kind: "search",
            label: "Search".to_string(),
            resource: crate::tasks::Resource::Io,
            class: crate::tasks::Class::Action,
            total: 0,
            writes_disk: false,
        },
        move || {
            // What a hit may show depends on its collection (#707): nothing from inside a shut lock, Sensitive hits marked for the page
            let hits = crate::missing::search_hits(&catalog, catalog.search(&text, limit.min(50))?);
            let privs = catalog.collection_privacy_all()?;
            Ok(crate::privacy::filter_hits(hits, &privs, &state, std::time::Instant::now()))
        },
    )
    .await
}

// ---------------------------------------------------------------- words (#790 step 2)
// Search by what the photos show, and the editable list of tag words. Both exist only where the image-text model's text side is installed
// (`describe_words::words_available`); without it these answer "not available" and the page shows nothing of them.

/// Whether word search and the editable word list are on: the image-text model's text side is installed.
#[tauri::command(async)]
pub fn library_words_available() -> bool {
    lib::describe_words::words_available()
}

/// The tag-word list as the page's editor shows it.
#[derive(serde::Serialize)]
pub struct DescribeWords {
    pub available: bool,
    pub words: Vec<lib::describe_words::TagWord>,
    /// The list as it starts, for the editor's "back to the starting list".
    pub defaults: Vec<lib::describe_words::TagWord>,
}

#[tauri::command(async)]
pub fn describe_words_get() -> DescribeWords {
    DescribeWords { available: lib::describe_words::words_available(), words: lib::describe_words::load_words(), defaults: lib::describe_words::default_words() }
}

// Keeping the person's tag-word list is the row `describe.words.set` (commands/saves.rs).

/// A search-by-words hit: the photo as a search names it (with its collection's privacy marks) and how well it fits the phrase.
#[derive(serde::Serialize, Clone, Debug)]
pub struct WordsHit {
    #[serde(flatten)]
    pub hit: crate::privacy::PrivacyHit,
    pub score: f32,
}

/// Photos that look like `text` (up to `limit`, best first) under `scope` (a collection's folder; blank: the whole library): the stored image
/// embeddings against the phrase. What a hit may show follows privacy exactly as `library_search` does (#707): nothing from a shut lock, Sensitive
/// hits marked. Empty when the text side is not installed or the phrase is blank.
pub fn words_hits(
    cat: &storylight_catalog::Catalog,
    state: &crate::privacy::PrivacyState,
    text: &str,
    scope: &str,
    limit: usize,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<WordsHit>, String> {
    let text = text.trim();
    if text.is_empty() || !lib::describe_words::words_available() {
        return Ok(Vec::new());
    }
    let now = std::time::Instant::now();
    let shut = crate::privacy::shut_collections(cat, state, now)?;
    let mut gone = crate::missing::Gone::new(cat);
    let paths: Vec<String> = cat
        .analysis_under(scope)
        .map_err(err)?
        .into_iter()
        .map(|(p, ..)| p)
        .filter(|p| !shut.iter().any(|(c, _)| ing::pathkey::is_under(p, c)))
        .filter(|p| !gone.has(p))
        .collect();
    let ranked = match lib::describe_words::search_words(text, &paths, limit, stop) {
        Some(Ok(r)) => r,
        Some(Err(e)) => return Err(e),
        None => return Ok(Vec::new()),
    };
    // each hit's collection: the registered folder it is in (the longest), as a photo hit of the catalog's own search names it
    let mut roots: Vec<String> = cat.collections().map_err(err)?.into_iter().map(|(p, ..)| ing::pathkey::canon(&p)).collect();
    roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
    let scores: std::collections::HashMap<String, f32> = ranked.iter().map(|h| (h.path.clone(), h.score)).collect();
    let hits: Vec<storylight_catalog::SearchHit> = ranked
        .into_iter()
        .map(|h| storylight_catalog::SearchHit {
            kind: storylight_catalog::SearchKind::Photo,
            name: ing::pathkey::file_name(&h.path).to_string(),
            collection: roots.iter().find(|r| ing::pathkey::is_under(&h.path, r)).cloned().unwrap_or_default(),
            path: h.path,
            member: None,
            members: Vec::new(),
            fuzzy: false,
            facts: None,
        })
        .collect();
    let privs = cat.collection_privacy_all().map_err(err)?;
    Ok(crate::privacy::filter_hits(hits, &privs, state, now)
        .into_iter()
        .map(|hit| {
            let score = scores.get(&hit.hit.path).copied().unwrap_or(0.0);
            WordsHit { hit, score }
        })
        .collect())
}

/// The palette's one word search at a time (#1196): the newer one's flag takes the place of the older one's, which is set. Returns the newer flag.
fn newest_search(slot: &std::sync::Mutex<Option<storylight_pipeline::CancelFlag>>) -> storylight_pipeline::CancelFlag {
    let flag = storylight_pipeline::CancelFlag::default();
    if let Some(older) = slot.lock().unwrap_or_else(|e| e.into_inner()).replace(flag.clone()) {
        older.set();
    }
    flag
}

static PALETTE_SEARCH: std::sync::Mutex<Option<storylight_pipeline::CancelFlag>> = std::sync::Mutex::new(None);

/// The palette's search by words (see [`words_hits`]), as a job: reading every photo's stored embedding is disk work, and the user is waiting.
#[tauri::command]
pub async fn library_words_search(
    cat: tauri::State<'_, CatalogState>,
    state: tauri::State<'_, crate::privacy::PrivacyState>,
    text: String,
    scope: Option<String>,
    limit: usize,
) -> Result<Vec<WordsHit>, String> {
    // whatever is asked now, the older search is over; a blank phrase asks for nothing more (the palette closing, or its text changing)
    let flag = newest_search(&PALETTE_SEARCH);
    if text.trim().is_empty() || !lib::describe_words::words_available() {
        return Ok(Vec::new());
    }
    let catalog = cat.0.clone();
    let state = state.inner().clone();
    crate::tasks::run_job_task_noting(
        crate::tasks::Spec { kind: "search", label: "Search by words".to_string(), resource: crate::tasks::Resource::Io, class: crate::tasks::Class::Action, total: 0, writes_disk: false },
        move |task| {
            crate::tasks::register_cancel(task, flag.clone());
            let hits = if flag.is_set() {
                Vec::new()
            } else {
                words_hits(&catalog, &state, &text, scope.as_deref().unwrap_or(""), limit.clamp(1, 50), &|| flag.is_set()).map_err(anyhow::Error::msg)?
            };
            // a stopped search read only part of the library: its hits are no answer
            Ok(if flag.is_set() { (Vec::new(), true) } else { (hits, false) })
        },
        |(_, stopped)| if *stopped { "stopped" } else { "done" }.to_string(),
    )
    .await
    .map(|(hits, _)| hits)
}

// Setting a flag is a message now: the `photo.flag.set` request, received by
// `commands::flag` (which also records it for undo).

// ---------------------------------------------------------------- home screen

#[derive(serde::Serialize)]
pub struct StackCard {
    pub collection: String,
    pub collection_name: String,
    pub name: Option<String>,
    pub count: usize,
    /// A few frame paths to draw the little stack, earliest first.
    pub sample: Vec<String>,
    /// Each sample frame's file name, in the same order (the page names the anchor frame without splitting a path, #1070 A3).
    pub sample_leaves: Vec<String>,
    /// The tier of its collection (#919): recent, less_recent or older.
    pub tier: &'static str,
}

/// The file names of `paths`, one for each, as the place module reads them.
pub fn leaves_of(paths: &[String]) -> Vec<String> {
    paths.iter().map(|p| storylight_ingest::place::Place::file_text(p).map(|pl| pl.leaf).unwrap_or_else(|| p.clone())).collect()
}

#[derive(serde::Serialize)]
pub struct PhotoCard {
    pub path: String,
    pub filename: String,
    /// The collection it is from, and that collection's tier (#919).
    pub collection: String,
    pub tier: &'static str,
}

/// A collection as the home screen wants it: identity, a few sample frames for
/// the slideshow cover, and one nominee frame per stack for the strip.
#[derive(serde::Serialize)]
pub struct CollCard {
    pub path: String,
    pub name: String,
    pub count: usize,
    pub start: String,
    pub end: String,
    pub sample: Vec<String>,
    /// Up to a few representative frames, one per stack (scene), for the tile's
    /// stack strip. Chosen cheaply by time-gap scenes for now.
    pub stacks: Vec<String>,
    /// Is this shoot mostly portrait? From the stored, display-oriented
    /// dimensions (#141), so the Welcome tile can pick its footprint without
    /// loading six thumbnails off-DOM to measure them. `None` when the EXIF pass
    /// has not reached this folder — the UI then falls back to probing.
    pub portrait: Option<bool>,
    /// Locked (#707): the page shows a generic icon and asks the password; a locked tile that is not open carries no frames.
    pub locked: bool,
    /// Locked and not open now: the tile is a name and an icon, and a click asks the password.
    pub closed: bool,
    pub sensitive: bool,
    /// How recently the collection was shot, as Welcome mixes them (#919): recent, less_recent or older. Empty where Welcome is not the reader.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub tier: &'static str,
}

/// A photo file that exists ([`ing::is_media_path`] checks the name only). The name is checked first: a sidecar or
/// any other file is then never statted (#415).
pub(crate) fn is_media_file(p: &Path) -> bool {
    ing::is_media_path(p) && p.is_file()
}

/// One nominee frame per stack (scene), up to `k`, spread across the shoot.
/// Stacks are found by capture-time gaps only — cheap, no image decoding — and
/// each nominee is the scene's middle frame. Lightweight stand-in until the real
/// visual grouping + "best frame" (sharpness) picks it.
fn scene_samples(listing: &[lib::MediaEntry], k: usize, gap_secs: i64) -> Vec<String> {
    // From the folder's one listing (#299): a file with no modification time is left out, as before.
    let mut files: Vec<(i64, PathBuf)> = listing.iter().filter_map(|f| Some((f.mtime?, f.path.clone()))).collect();
    // A DNG is never a nominee while the folder has another kind of photo (#792).
    if files.iter().any(|(_, p)| !lib::is_dng(p)) {
        files.retain(|(_, p)| !lib::is_dng(p));
    }
    files.sort_by_key(|(e, _)| *e);
    if files.is_empty() {
        return Vec::new();
    }
    let all: Vec<PathBuf> = files.iter().map(|(_, p)| p.clone()).collect();

    let mut scenes: Vec<Vec<PathBuf>> = Vec::new();
    let mut prev: Option<i64> = None;
    for (e, p) in &files {
        if prev.map_or(true, |pe| e - pe > gap_secs) {
            scenes.push(Vec::new());
        }
        scenes.last_mut().unwrap().push(p.clone());
        prev = Some(*e);
    }

    let n = scenes.len();
    // Enough distinct scenes: one nominee from the middle of k scenes spread out.
    if n >= 3 {
        let pick: Vec<usize> = if n <= k {
            (0..n).collect()
        } else {
            (0..k).map(|i| i * (n - 1) / (k - 1)).collect()
        };
        return pick
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .filter_map(|i| {
                let scene = &scenes[i];
                scene.get(scene.len() / 2).map(|p| ing::pathkey::from_path(p))
            })
            .collect();
    }

    // Too few time-scenes — often a shoot whose file timestamps were flattened by
    // a past copy, so the whole folder looks like one moment. Fall back to frames
    // spread evenly across the collection by position, so the preview strip still
    // appears rather than the card looking empty. (Real per-stack nominees are the
    // grouping-aware upgrade, once grouping is cheap enough to run here.)
    let m = all.len();
    let count = k.min(m);
    let idxs: Vec<usize> = if count <= 1 {
        vec![m / 2]
    } else {
        (0..count).map(|i| i * (m - 1) / (count - 1)).collect()
    };
    idxs.into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|i| all.get(i).map(|p| ing::pathkey::from_path(p)))
        .collect()
}

#[derive(serde::Serialize)]
pub struct HomeData {
    pub recent_collections: Vec<CollCard>,
    pub random_stacks: Vec<StackCard>,
    pub recent_photos: Vec<PhotoCard>,
    pub has_any: bool,
    /// Imports that never finished (the app closed or crashed mid-copy): the Import tile says so (#551).
    pub unfinished_imports: usize,
    /// The modification time (unix seconds) of every photo a tile draws (covers, strips, stack sheets, recent photos), by canonical path.
    /// The page notes them before it draws, so the tile's thumbnail URL carries the version and a photo changed on disk gets a new
    /// address instead of its old picture, which the webview keeps for the whole session (thumb:// is `immutable`, #245).
    pub versions: std::collections::BTreeMap<String, i64>,
    /// How the tiles drawn from split by how recently their collections were shot (#919).
    pub mix: HomeMix,
    /// A few more of each kind, drawn after the plan's own lists from the same mix, for the page to put in the place of a tile that goes (#1041):
    /// a collection that is archived, made sensitive, locked, removed or emptied during the run leaves Welcome at once, and ITS slot takes the next
    /// of its kind from here, so no other tile changes and nothing is asked of the catalog.
    pub reserve: HomeReserve,
    /// The image count of every collection, canonical path -> photos directly in it, for the tile sizes (#1059): the catalog's own count from one grouped
    /// read, and for a collection the plan draws the exact count of its folder's listing. It comes WITH the plan, so the first draw has the sizes and
    /// nothing is laid out again when they arrive. (Welcome used to ask `collection_image_counts`, which walked every folder, as a second call.)
    pub counts: Vec<(String, u32)>,
    /// The undecodable files of the whole catalog, full path -> reason (what `library_undecodable` with no path says), so the first draw has it too.
    pub undecodable: std::collections::BTreeMap<String, String>,
}

/// What stands ready to take the place of a tile that goes (#1041). Never a hidden (Archived, Sensitive, Locked) collection or a photo of one; not a
/// tile of the plan.
#[derive(serde::Serialize, Default)]
pub struct HomeReserve {
    pub collections: Vec<CollCard>,
    pub stacks: Vec<StackCard>,
    pub photos: Vec<PhotoCard>,
}

/// The mix of what Welcome was given to draw (#919), for Claude's `screen_get` and the tests: how many tiles came from a RECENT collection (one of
/// the 8 most recently shot), a LESS RECENT one (shot in the 12 months before those) and an OLDER one, out of how many collections Welcome may
/// draw from, and the seed of the visit.
#[derive(serde::Serialize, Clone, Debug, Default, PartialEq)]
pub struct HomeMix {
    pub recent: usize,
    pub less_recent: usize,
    pub older: usize,
    pub collections: usize,
    pub seed: u64,
}

/// A file's modification time in unix seconds, as `media_listing` reads it (so a tile and a frame list version a photo alike).
fn file_mtime(path: &str) -> Option<i64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(chrono::DateTime::<chrono::Local>::from(t).timestamp())
}

/// A stack's file names without the DNGs, unless every file is one (#792: a DNG is never shown for a stack while another kind is).
fn non_dng_names(files: &[String]) -> Vec<&String> {
    let other: Vec<&String> = files.iter().filter(|f| !f.to_ascii_lowercase().ends_with(".dng")).collect();
    if other.is_empty() {
        files.iter().collect()
    } else {
        other
    }
}

/// Up to `k` media paths spread evenly across a folder, by sorted filename.
fn sample_frames(listing: &[lib::MediaEntry], k: usize) -> Vec<String> {
    let mut files: Vec<PathBuf> = listing.iter().map(|f| f.path.clone()).collect();
    // A DNG is never a sample while the folder has another kind of photo (#792).
    if files.iter().any(|p| !lib::is_dng(p)) {
        files.retain(|p| !lib::is_dng(p));
    }
    files.sort();
    if files.is_empty() {
        return Vec::new();
    }
    spread_indices(files.len(), k).into_iter().map(|i| ing::pathkey::from_path(&files[i])).collect()
}

/// Up to `k` indices spread evenly over `0..n`, the first and the last included (one wanted is the middle one). It used to divide
/// by `k` and so sampled only the first part of a small folder (LIB-76).
fn spread_indices(n: usize, k: usize) -> Vec<usize> {
    let count = k.min(n);
    match count {
        0 => Vec::new(),
        1 => vec![(n - 1) / 2],
        _ => (0..count).map(|i| i * (n - 1) / (count - 1)).collect::<std::collections::BTreeSet<_>>().into_iter().collect(),
    }
}

/// How many collection tiles, stack tiles and photo fillers Welcome is given to draw from. The page shows as many as fit its window, from the
/// front of each list, and each list is in the mix's own order (recent, less recent, recent, older), so any front part is the mix (#919).
const HOME_COLLECTIONS: usize = 10;
const HOME_STACKS: usize = 10;
const HOME_PHOTOS: usize = 48;
/// How many more of each kind are drawn after the plan, for the places of tiles that go (#1041).
const HOME_RESERVE: usize = 3;

/// What Welcome shows: a mix of collections shot recently, less recently and long ago (#919), by the date of each collection's newest photo,
/// not by what was opened last. Read-only; missing files/folders are skipped so the home screen never shows dead tiles. `seed` is the visit's:
/// the same seed and catalog give the same tiles, and a new visit brings a new seed.
#[tauri::command]
pub async fn home_data(cat: tauri::State<'_, CatalogState>, seed: Option<u64>) -> Result<HomeData, String> {
    let cat = CatalogState(cat.0.clone());
    let seed = seed.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1));
    crate::tasks::blocking(move || {
        let (data, times) = home_data_timed(&cat, seed);
        crate::applog::perf(&times.line(&data), times.total_ms.get(), 1000.0); // #1059: where Welcome's plan spends its time
        Ok(data)
    })
    .await
}

/// Where `home_data` spent its time (#1059 step 1: measuring only; nothing here changes what is drawn). The parts overlap on purpose, as the
/// work does: the listings and the fillers happen inside the collection, stack and photo passes, and the file checks inside all of them.
/// `Cell`s, because the passes' closures each borrow it.
#[derive(Default)]
struct HomeTimes {
    total_ms: std::cell::Cell<f64>,
    /// the catalog's own reads at the start (collections, privacy, the one grouped read of newest dates and counts); no folder is checked up front (#1059)
    catalog_ms: std::cell::Cell<f64>,
    /// the part of that which is the one grouped read of dates and counts
    stats_ms: std::cell::Cell<f64>,
    /// the three passes of the mix, and the part of each that went on the extra "reserve" picks (#1041)
    collections_ms: std::cell::Cell<f64>,
    stacks_ms: std::cell::Cell<f64>,
    photos_ms: std::cell::Cell<f64>,
    reserve_ms: std::cell::Cell<f64>,
    /// the folder reads (media listings), the filler candidate lists, and every file check (is_file / mtime) the plan made
    listings_n: std::cell::Cell<u32>,
    listings_ms: std::cell::Cell<f64>,
    fillers_n: std::cell::Cell<u32>,
    fillers_ms: std::cell::Cell<f64>,
    checks_n: std::cell::Cell<u32>,
    checks_ms: std::cell::Cell<f64>,
}

impl HomeTimes {
    /// Run `f`, adding its time to `ms` (and one to `n`, when given).
    fn timed<T>(ms: &std::cell::Cell<f64>, n: Option<&std::cell::Cell<u32>>, f: impl FnOnce() -> T) -> T {
        let t = std::time::Instant::now();
        let out = f();
        ms.set(ms.get() + t.elapsed().as_secs_f64() * 1000.0);
        if let Some(n) = n {
            n.set(n.get() + 1);
        }
        out
    }

    /// One file check (a stat), counted and timed.
    fn check<T>(&self, f: impl FnOnce() -> T) -> T {
        Self::timed(&self.checks_ms, Some(&self.checks_n), f)
    }

    /// The one log line: every part in ms with its count, and what the plan held.
    fn line(&self, d: &HomeData) -> String {
        format!(
            "home_data parts [catalog reads {:.0} ms, of which the grouped dates-and-counts read {:.0} ms, collections pass {:.0} ms, stacks pass {:.0} ms, photos pass {:.0} ms, of which the reserve picks {:.0} ms; inside those: folder listings {} in {:.0} ms, filler lists {} in {:.0} ms, file checks {} in {:.0} ms; plan: {} collections, {} stacks, {} photos, reserve {}]",
            self.catalog_ms.get(),
            self.stats_ms.get(),
            self.collections_ms.get(),
            self.stacks_ms.get(),
            self.photos_ms.get(),
            self.reserve_ms.get(),
            self.listings_n.get(),
            self.listings_ms.get(),
            self.fillers_n.get(),
            self.fillers_ms.get(),
            self.checks_n.get(),
            self.checks_ms.get(),
            d.recent_collections.len(),
            d.random_stacks.len(),
            d.recent_photos.len(),
            d.reserve.collections.len() + d.reserve.stacks.len() + d.reserve.photos.len(),
        )
    }
}

/// Which of what Welcome's plan draws is gone (#1012): a collection that is no longer in the catalog or no longer a folder, or that Welcome must now leave
/// out (Archived, Sensitive or Locked: #707, it leaves at once, not at the next launch), and a photo whose file is not there or that lies in such a
/// collection. Read-only and stat only: no photo is opened. The page asks with the plan's own paths, so it is bounded by what Welcome draws.
#[tauri::command]
pub async fn home_gone(cat: tauri::State<'_, CatalogState>, collections: Vec<String>, photos: Vec<String>) -> Result<Vec<String>, String> {
    let cat = CatalogState(cat.0.clone());
    crate::tasks::blocking(move || {
        let known: std::collections::HashSet<String> = cat.0.collections().unwrap_or_default().iter().map(|(p, ..)| ing::pathkey::canon(p)).collect();
        let hidden = crate::privacy::hidden_from_home(&cat.0.collection_privacy_all().unwrap_or_default());
        Ok(home_gone_of(&known, &hidden, &|p| std::path::Path::new(p).exists(), &|p| std::path::Path::new(p).is_dir(), &collections, &photos))
    })
    .await
}

/// [`home_gone`] with what it reads passed in, for the tests: `known` (canonical collection paths), `hidden` (canonical paths Welcome leaves out),
/// and the two stats.
fn home_gone_of(
    known: &std::collections::HashSet<String>,
    hidden: &std::collections::HashSet<String>,
    file_exists: &dyn Fn(&str) -> bool,
    is_dir: &dyn Fn(&str) -> bool,
    collections: &[String],
    photos: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    for c in collections {
        if !known.contains(&ing::pathkey::canon(c)) || !is_dir(c) || crate::privacy::is_hidden(c, hidden) {
            out.push(c.clone());
        }
    }
    for p in photos {
        if !file_exists(p) || crate::privacy::is_hidden(p, hidden) {
            out.push(p.clone());
        }
    }
    out
}

/// One collection's photos for the filler tiles, best first (#919): the photos recently viewed in it (only a RECENT collection's), its picks, the
/// first photo of each of its stacks, the scene nominees, then any photo; never a reject.
fn filler_candidates(cat: &CatalogState, dir: &str, files: &[lib::MediaEntry], stacks: &[&ing::GroupingStack], viewed: &[String], recent_tier: bool, rng: &mut home_mix::Rng) -> Vec<String> {
    let flags = cat.0.flags_under(dir).unwrap_or_default();
    // the listing's own spelling of each path, by canonical path: the page draws these, and a tile's picture is found by it
    let spelled: std::collections::HashMap<String, String> = files
        .iter()
        .map(|f| {
            let s = ing::pathkey::from_path(&f.path);
            (ing::pathkey::canon(&s), s)
        })
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut add = |key: &str, out: &mut Vec<String>| {
        let key = ing::pathkey::canon(key);
        if flags.get(&key).is_some_and(|f| *f < 0) || !seen.insert(key.clone()) {
            return;
        }
        if let Some(s) = spelled.get(&key) {
            out.push(s.clone());
        }
    };
    if recent_tier {
        for v in viewed.iter().filter(|v| ing::pathkey::is_under(v, &ing::pathkey::canon(dir))) {
            add(v, &mut out);
        }
    }
    let mut picks: Vec<&String> = spelled.iter().filter(|(k, _)| flags.get(*k) == Some(&1)).map(|(_, s)| s).collect();
    picks.sort();
    let mut picks: Vec<String> = picks.into_iter().cloned().collect();
    rng.shuffle(&mut picks);
    for p in &picks {
        add(p, &mut out);
    }
    let base = ing::pathkey::from_path(&PathBuf::from(dir));
    let mut covers: Vec<String> = stacks
        .iter()
        .filter_map(|s| non_dng_names(&s.files).first().map(|f| ing::pathkey::join(&base, f)))
        .collect();
    rng.shuffle(&mut covers);
    for c in &covers {
        add(c, &mut out);
    }
    for n in scene_samples(files, 12, 120) {
        add(&n, &mut out);
    }
    for n in sample_frames(files, 40) {
        add(&n, &mut out);
    }
    out
}

fn home_data_now(cat: &CatalogState, seed: u64) -> HomeData {
    home_data_timed(cat, seed).0
}

fn home_data_timed(cat: &CatalogState, seed: u64) -> (HomeData, HomeTimes) {
    let times = HomeTimes::default();
    let whole = std::time::Instant::now();
    let data = home_data_with(cat, seed, &times);
    times.total_ms.set(whole.elapsed().as_secs_f64() * 1000.0);
    (data, times)
}

fn home_data_with(cat: &CatalogState, seed: u64, times: &HomeTimes) -> HomeData {
    let began = std::time::Instant::now();
    // Welcome shows nothing from an Archived, Sensitive or Locked collection (#707): not its tile, its stacks or its recent photos.
    let hidden = crate::privacy::hidden_from_home(&cat.0.collection_privacy_all().unwrap_or_default());
    let colls = cat.0.collections().unwrap_or_default();
    let known: std::collections::HashMap<String, String> = colls
        .iter()
        .map(|(path, ..)| (path.to_ascii_lowercase(), path.clone()))
        .collect();
    let cover_of = |path: &str| -> Option<String> {
        colls.iter().find(|(p, ..)| p.eq_ignore_ascii_case(path)).and_then(|(_, _, _, c)| c.clone())
    };
    let name_of = |path: &str| -> String {
        colls
            .iter()
            .find(|(p, ..)| p.eq_ignore_ascii_case(path))
            .map(|(_, n, ..)| n.clone())
            .unwrap_or_else(|| ing::pathkey::display_name(path))
    };
    let grouping_names = cat.0.names(SCOPE).unwrap_or_default();

    // The collections Welcome may draw from, each with the date of its newest photo (its capture date, from the catalog: no folder is read for it).
    // No folder is checked up front (#1059): the mixer only picks a collection whose folder lists at least one photo, so one that is missing or offline is
    // listed when it comes up and skipped; only the few it considers are ever touched. The newest dates and the counts are ONE grouped catalog read.
    let all: Vec<String> = colls.iter().map(|(p, ..)| ing::pathkey::canon(p)).collect();
    let stats = HomeTimes::timed(&times.stats_ms, None, || cat.0.folder_stats_for(&all).unwrap_or_default());
    let stat_of = |k: usize| stats.get(k).cloned().unwrap_or_default();
    let keep: Vec<usize> = (0..all.len()).filter(|&k| !crate::privacy::is_hidden(&all[k], &hidden)).collect();
    let dirs: Vec<String> = keep.iter().map(|&k| all[k].clone()).collect();
    let newest: Vec<Option<i64>> = keep.iter().map(|&k| stat_of(k).newest).collect();
    // the tile sizes' population: the catalog's count of each collection; a collection the plan draws gets its listing's exact count below
    let mut counts: std::collections::BTreeMap<String, u32> = all.iter().enumerate().map(|(k, p)| (p.clone(), stat_of(k).photos as u32)).collect();
    times.catalog_ms.set(began.elapsed().as_secs_f64() * 1000.0);
    let tier_of = home_mix::tiers_of(&newest, home_mix::recent_count(HOME_COLLECTIONS + HOME_STACKS + HOME_PHOTOS));
    let mut mixer = home_mix::Mixer::new(tier_of.clone(), seed);
    let mut rng = home_mix::Rng::new(seed.rotate_left(17) ^ 0xA5A5);

    // Each chosen collection's folder is read once, when it is first asked about.
    let mut listings: std::collections::HashMap<usize, Vec<lib::MediaEntry>> = std::collections::HashMap::new();
    let listing = |i: usize, listings: &mut std::collections::HashMap<usize, Vec<lib::MediaEntry>>| {
        listings.entry(i).or_insert_with(|| HomeTimes::timed(&times.listings_ms, Some(&times.listings_n), || lib::media_listing(&dirs[i]))).len()
    };

    let mut versions: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    let mut units_by_dir: std::collections::HashMap<String, Units> = std::collections::HashMap::new(); // each folder's, worked out once (#1113)
    let mut recent_collections: Vec<CollCard> = Vec::new();
    let mut tiled: std::collections::HashSet<usize> = std::collections::HashSet::new(); // a collection has one tile of its own
    mixer.new_list();
    let pass = std::time::Instant::now();
    for k in 0..HOME_COLLECTIONS + HOME_RESERVE {
        let step = std::time::Instant::now();
        let Some((i, tier)) = mixer.pick(home_mix::slot_tier(k), |i| !tiled.contains(&i) && listing(i, &mut listings) > 0) else { break };
        tiled.insert(i);
        let p = &dirs[i];
        let files = &listings[&i];
        let mut c = lib::describe_collection_from(p, &name_of(p), cover_of(p).as_deref(), files);
        counts.insert(p.clone(), c.count as u32); // a drawn tile is sized by what its folder holds
        let units = units_by_dir.entry(p.clone()).or_insert_with(|| units_stored(&cat.0, p).unwrap_or_default());
        c.count -= folded_among(units, files); // ...and says how many photos that is: a bracket is one (#1113)
        apply_exif_dates(&cat.0, &mut c); // #60: real EXIF dates on the tile
        let mtimes: std::collections::HashMap<String, i64> =
            files.iter().filter_map(|f| Some((ing::pathkey::canon(&ing::pathkey::from_path(&f.path)), f.mtime?))).collect();
        let card = CollCard {
            path: c.path,
            name: c.name,
            count: c.count,
            start: c.start,
            end: c.end,
            // The slideshow uses the first six; the rest feed the Welcome screen's 1x1 filler pool
            sample: sample_frames(files, 20),
            // Up to six per-scene nominees for the tile's strip; smaller tiles show fewer.
            stacks: scene_samples(files, 6, 120),
            portrait: portrait_of(&cat.0, p),
            locked: false, // (Welcome leaves Locked collections out altogether)
            closed: false,
            sensitive: false,
            tier: tier.name(),
        };
        // The versions of the photos this tile draws, from the listing already read (no stat per file).
        for p in card.sample.iter().chain(&card.stacks) {
            let k = ing::pathkey::canon(p);
            if let Some(m) = mtimes.get(&k) {
                versions.insert(k, *m);
            }
        }
        recent_collections.push(card);
        if k >= HOME_COLLECTIONS {
            times.reserve_ms.set(times.reserve_ms.get() + step.elapsed().as_secs_f64() * 1000.0);
        }
    }
    times.collections_ms.set(pass.elapsed().as_secs_f64() * 1000.0);

    let reserve_collections = recent_collections.split_off(recent_collections.len().min(HOME_COLLECTIONS));
    // Kept stacks (the user's own, not the scan's draft suggestions: those are always the newest and would crowd them out, #300) of the
    // collections Welcome draws from, a stack of more than one photo. Each collection gives its stacks in this visit's random order.
    let all_stacks = cat.0.kept_stacks_all().unwrap_or_default();
    let stacks_of = |i: usize| -> Vec<&ing::GroupingStack> {
        let own = dirs[i].to_ascii_lowercase();
        all_stacks.iter().filter(|p| p.collection.to_ascii_lowercase() == own && p.files.len() > 1 && known.contains_key(&p.collection)).collect()
    };
    let mut stack_left: std::collections::HashMap<usize, Vec<(&ing::GroupingStack, Vec<String>, usize)>> = std::collections::HashMap::new();
    let mut random_stacks: Vec<StackCard> = Vec::new();
    mixer.new_list();
    let pass = std::time::Instant::now();
    for k in 0..HOME_STACKS + HOME_RESERVE {
        let step = std::time::Instant::now();
        let wanted = home_mix::slot_tier(k);
        let picked = mixer.pick(wanted, |i| {
            let left = stack_left.entry(i).or_insert_with(|| {
                let dir = known.get(&dirs[i].to_ascii_lowercase()).cloned().unwrap_or_else(|| dirs[i].clone());
                let base = PathBuf::from(&dir);
                let units = units_by_dir.entry(dirs[i].clone()).or_insert_with(|| units_stored(&cat.0, &dir).unwrap_or_default());
                let mut mine: Vec<(&ing::GroupingStack, Vec<String>, usize)> = stacks_of(i)
                    .into_iter()
                    .filter_map(|p| {
                        // #1113: a stack that is one bracket is one photo, so it is no stack to show
                        let paths: Vec<String> = p.files.iter().map(|f| ing::pathkey::canon(&ing::pathkey::join(&dir, f))).collect();
                        let count = photos_among(units, &paths);
                        if count < 2 {
                            return None;
                        }
                        // Sample a few evenly across the stack for the stack. A DNG is never a stack's sample while it has another kind of photo (#792).
                        let pool = non_dng_names(&p.files);
                        let m = pool.len();
                        let sample: Vec<String> = (0..4.min(m))
                            .map(|j| j * (m.saturating_sub(1)) / 3.max(1))
                            .collect::<std::collections::BTreeSet<_>>()
                            .into_iter()
                            .map(|j| ing::pathkey::join(&ing::pathkey::from_path(&base), pool[j]))
                            .filter(|pp| times.check(|| PathBuf::from(pp).is_file()))
                            .collect();
                        (!sample.is_empty()).then_some((p, sample, count))
                    })
                    .collect();
                rng.shuffle(&mut mine);
                mine
            });
            !left.is_empty()
        });
        let Some((i, tier)) = picked else { break };
        let (p, sample, count) = stack_left.get_mut(&i).and_then(|l| l.pop()).expect("the pick said one is left");
        let dir = known.get(&p.collection).cloned().unwrap_or_else(|| dirs[i].clone());
        for pp in &sample {
            if let Some(m) = times.check(|| file_mtime(pp)) {
                versions.insert(ing::pathkey::canon(pp), m);
            }
        }
        // The stack's own name, or the grouping name the user gave it in the library view (keyed by "dir|anchor"; the anchor is one of the
        // stack's files) — older renames only wrote the latter.
        let name = p.name.clone().or_else(|| p.files.iter().find_map(|f| grouping_names.get(&lib::grouping_key(&dir, f)).cloned()));
        random_stacks.push(StackCard { collection: dir.clone(), collection_name: name_of(&dir), name, count, sample_leaves: leaves_of(&sample), sample, tier: tier.name() });
        if k >= HOME_STACKS {
            times.reserve_ms.set(times.reserve_ms.get() + step.elapsed().as_secs_f64() * 1000.0);
        }
    }
    times.stacks_ms.set(pass.elapsed().as_secs_f64() * 1000.0);

    let reserve_stacks = random_stacks.split_off(random_stacks.len().min(HOME_STACKS));

    // The filler photos (the grid fills with them after the collections and the stacks): from each chosen collection its best, never a reject.
    // The photos viewed recently still come, but only from a RECENT collection and under the same cap (#919).
    let viewed: Vec<String> = cat.0.recents("photo", 60).unwrap_or_default();
    let mut left: std::collections::HashMap<usize, std::collections::VecDeque<String>> = std::collections::HashMap::new();
    let mut recent_photos: Vec<PhotoCard> = Vec::new();
    mixer.new_list();
    let pass = std::time::Instant::now();
    for k in 0..HOME_PHOTOS + HOME_RESERVE {
        let step = std::time::Instant::now();
        let wanted = home_mix::slot_tier(k);
        let picked = mixer.pick(wanted, |i| {
            if !left.contains_key(&i) {
                listing(i, &mut listings);
                let mine = stacks_of(i);
                let c = HomeTimes::timed(&times.fillers_ms, Some(&times.fillers_n), || {
                    filler_candidates(cat, &dirs[i], &listings[&i], &mine, &viewed, tier_of[i] == home_mix::Tier::Recent, &mut rng)
                });
                left.insert(i, c.into());
            }
            !left[&i].is_empty()
        });
        let Some((i, tier)) = picked else { break };
        let path = left.get_mut(&i).and_then(|l| l.pop_front()).expect("the pick said one is left");
        if let Some(m) = times.check(|| file_mtime(&path)) {
            versions.insert(ing::pathkey::canon(&path), m);
        }
        recent_photos.push(PhotoCard {
            filename: PathBuf::from(&path).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            path,
            collection: dirs[i].clone(),
            tier: tier.name(),
        });
        if k >= HOME_PHOTOS {
            times.reserve_ms.set(times.reserve_ms.get() + step.elapsed().as_secs_f64() * 1000.0);
        }
    }
    times.photos_ms.set(pass.elapsed().as_secs_f64() * 1000.0);

    let reserve_photos = recent_photos.split_off(recent_photos.len().min(HOME_PHOTOS));
    let count = |t: &str| recent_collections.iter().map(|c| c.tier).chain(random_stacks.iter().map(|s| s.tier)).chain(recent_photos.iter().map(|p| p.tier)).filter(|x| *x == t).count();
    let mix = HomeMix {
        recent: count("recent"),
        less_recent: count("less_recent"),
        older: count("older"),
        collections: dirs.len(),
        seed,
    };
    let has_any = !known.is_empty();
    let unfinished_imports = crate::resume::unfinished_imports(&cat.0).len();
    let reserve = HomeReserve { collections: reserve_collections, stacks: reserve_stacks, photos: reserve_photos };
    let undecodable = cat.0.decode_errors_all().unwrap_or_default();
    HomeData { recent_collections, random_stacks, recent_photos, has_any, unfinished_imports, versions, mix, reserve, counts: counts.into_iter().collect(), undecodable }
}

/// Queue the quality pass for a collection and return its task id at once (#45
/// Phase B). The scores arrive as `quality/ranked` messages carrying the frames
/// of each stack as it is finished (`{collection, frames}`), then
/// `{collection, done: true}`; see `work.rs`. Each frame in a stack is judged in
/// its burst (the catalog's stacks and capture times), which tells a blink from
/// lowered lids held across the burst. Asking for a collection whose pass is
/// already running returns that pass's task id.
#[tauri::command]
pub async fn library_quality(cat: tauri::State<'_, CatalogState>, path: String, only: Option<Vec<String>>) -> Result<u64, String> {
    let catalog = cat.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // The stacks with their frames' capture times; a catalog that can't be
        // read judges every frame alone.
        let times: std::collections::HashMap<String, Option<i64>> =
            catalog.images_of(&path).unwrap_or_default().into_iter().map(|i| (i.path, i.captured_at)).collect();
        let time_of = |f: &str| times.get(&ing::pathkey::canon(&format!("{path}/{f}"))).copied().flatten();
        let stacks: Vec<Vec<lib::StackFrame>> = catalog
            .stacks_of(&path)
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.files.into_iter().map(|f| { let t = time_of(&f); (f, t) }).collect())
            .collect();
        crate::work::start_quality(catalog, &path, stacks, only.map(|o| o.into_iter().collect()))
    })
    .await
    .map_err(|e| e.to_string())
}

/// Collections whose raw check is running: one at a time per collection, so
/// the re-score its own message causes doesn't start a second.
static RAW_CHECKS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Releases a collection's place in [`RAW_CHECKS`] however the check ends.
struct RawCheckRunning(String);

impl Drop for RawCheckRunning {
    fn drop(&mut self) {
        RAW_CHECKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != self.0);
    }
}

/// Start the raw check of `path` (`lib::raw_check_collection`) as a chore, unless
/// one is already running for it. Its stacks and each frame's exposure come from
/// the catalog. After each round that decoded something it publishes
/// `quality/stale` `{ collection, frames }`: the view re-reads the scores of the stacks of those frames
/// (`library_quality` with `only`), which now judge them on their raw (#994: not the whole collection).
pub(crate) fn spawn_raw_check(catalog: std::sync::Arc<storylight_catalog::Catalog>, path: String) {
    let key = pathkey_of(&path);
    {
        let mut running = RAW_CHECKS.lock().unwrap_or_else(|e| e.into_inner());
        if running.contains(&key) {
            return;
        }
        running.push(key.clone());
    }
    let guard = RawCheckRunning(key);
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        let label = crate::applog::base(&path).to_string();
        let dir = path.clone();
        let t0 = std::time::Instant::now();
        let outcome = crate::tasks::run_job(
            crate::tasks::Spec {
                kind: "rawcheck",
                label: format!("Checking raws for blown highlights {label}"),
                resource: crate::tasks::Resource::IndexCpu,
                class: crate::tasks::Class::Chore,
                total: 0,
                writes_disk: true,
            },
            move || {
                let ev: std::collections::HashMap<String, f64> = catalog
                    .analysis_under(&dir)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|(p, exif, _)| {
                        let facts: ing::capture::ExifFacts = serde_json::from_str(exif.as_deref()?).ok()?;
                        Some((ing::pathkey::key_from_path(Path::new(&p)), lib::rawcheck::ev100(&facts)?))
                    })
                    .collect();
                let root = PathBuf::from(&dir);
                let stacks: Vec<Vec<(String, Option<f64>)>> = catalog
                    .stacks_of(&dir)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|stack| {
                        stack.files
                            .into_iter()
                            .map(|f| {
                                let ev = ev.get(&ing::pathkey::key_from_path(&root.join(&f))).copied();
                                (f, ev)
                            })
                            .collect()
                    })
                    .collect();
                let progress = std::sync::atomic::AtomicUsize::new(0);
                let collection = dir.clone();
                // Each frame's raw is counted as a job on the work queue (#45 B3b),
                // one at a time, this thread waiting: the lane limits and the
                // health trickle apply to it, and it runs behind every other chore.
                let report = lib::raw_check_collection_with(
                    &dir,
                    &stacks,
                    &progress,
                    &|frames| {
                        crate::bus_bridge::publish("quality/stale", serde_json::json!({ "collection": collection, "frames": frames }));
                    },
                    &|p| crate::work::raw_clip_via_queue(&collection, p),
                );
                Ok(report)
            },
        )
        .await;
        match outcome {
            Ok(r) => crate::applog::proc(&format!(
                "raw check DONE: {label} - {} flagged by the preview, {} raws checked, {} inferred clean, {} likely clipped, in {:.0} s",
                r.flagged,
                r.checked,
                r.inferred_clean,
                r.likely_clipped,
                t0.elapsed().as_secs_f64()
            )),
            Err(e) => crate::applog::warn("proc", &format!("raw check of {label} failed: {e}")),
        }
    });
}

/// Develop's raw decodes, offered for their clip count. Counting a decoded
/// plane takes tens of milliseconds, against the ~800 ms decode the raw check
/// would otherwise spend on the frame, so every frame opened in Develop (or
/// decoded ahead) gets its raw blown area for nothing.
///
/// Send and forget: the plane goes to one below-normal counting thread over a
/// channel holding one waiting plane, and is dropped when that is full (a
/// burst of arrow keys), so no decode, open or render thread ever waits for it
/// and at most two extra planes are held. A dropped frame is no loss: the raw
/// check decodes it itself if the preview flagged it.
pub fn offer_raw_clip(path: &str, decoded: &std::sync::Arc<storylight_pipeline::DecodedRaw>) {
    use std::sync::mpsc::{sync_channel, SyncSender};
    type Offer = (String, std::sync::Arc<storylight_pipeline::DecodedRaw>);
    static TX: std::sync::OnceLock<Option<SyncSender<Offer>>> = std::sync::OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = sync_channel::<Offer>(1);
        crate::spawn::spawn_named("sl-raw-clip", crate::spawn::Kind::Place(crate::spawn::Place::ThisCollection), crate::spawn::Prio::Lower, move || {
                for (path, d) in rx {
                    if lib::rawcheck::has_own_raw_count(&path) {
                        continue;
                    }
                    let Some((plane, w, h, crop, white, pattern)) = d.clip_inputs() else { continue };
                    let clip = lib::count_clipped_by_channel(plane, w, h, crop, white, pattern);
                    drop(d);
                    if let Some(clip) = clip {
                        if lib::store_raw_clip(&path, clip) {
                            crate::bus_bridge::publish("analysis/raw-blown", serde_json::json!({ "path": path }));
                        }
                    }
                }
            })
            .ok()
            .map(|_| tx)
    });
    if let Some(tx) = tx {
        let _ = tx.try_send((path.to_string(), decoded.clone()));
    }
}

/// EXIF pass (#EXIF-in-DB): read each frame's camera facts (make/model/serial/
/// lens/ISO/shutter/aperture/focal/orientation/capture time) once and store them
/// in the catalog — the hot `camera_model` + real `captured_at` as columns, the
/// full bag as a JSON blob. Incremental (skips frames already done) and runs on
/// the below-normal index pool, so it's a background chore. Returns how many new
/// frames it read. Metadata only — no pixel decode.
#[tauri::command(async)]
pub async fn library_exif(cat: tauri::State<'_, CatalogState>, path: String) -> Result<usize, String> {
    // Nothing to read on a drive that is not there (#870): no pass, and no failed reads to remember
    if crate::reach::is_offline(&cat.0, &path) {
        return Ok(0);
    }
    // Each photo's camera data is a job on the work queue, placed like any other work (#1004). This collection is the one on screen: the
    // others wait their turn behind it (#692). Its own pass already running (a quick second open): that one reads the folder, no second (#994).
    crate::exif_queue::run_one(&path, || exif_ranked(cat.0.clone(), path.clone())).await
}

/// What a header read found, stored: the one way it is written (the camera-data pass, and an MCP tool that needs a size stored before #1190).
pub(crate) fn store_exif(cat: &storylight_catalog::Catalog, read: Vec<(String, storylight_ingest::capture::ExifFacts)>) {
    // Photos the camera blended from several exposures: their picture keys take a marker (#716).
    storylight_ingest::multiexp::mark(read.iter().filter(|(_, f)| f.multi_exposure).map(|(p, _)| p));
    let rows: Vec<storylight_catalog::ExifRow> = read
        .into_iter()
        .map(|(p, f)| storylight_catalog::ExifRow {
            model: f.model.clone(),
            captured_at: f.captured_at,
            width: f.width,
            height: f.height,
            exif_json: serde_json::to_string(&f).ok(),
            path: p,
        })
        .collect();
    if let Err(e) = cat.set_exif_rows(&rows) {
        crate::applog::warn("proc", &format!("persist exif failed: {e}"));
    }
}

/// #1004: the camera-data pass as one job per photo on the work queue: the photos on screen are read first, the rest of
/// the collection behind them, another collection after both, and no pass-start throttle: each job passes the queue's gates (its lane, the
/// per-job trickle). What the pass does at its end: the multi-exposure markers, the capture times put back,
/// the search tags. Returns how many photos it read.
pub(crate) async fn exif_ranked(catalog: std::sync::Arc<storylight_catalog::Catalog>, path: String) -> Result<usize, String> {
    let label = crate::applog::base(&path).to_string();
    let t0 = std::time::Instant::now();
    let spec = crate::tasks::Spec {
        kind: "exif",
        label: format!("Reading camera info {label}"),
        resource: crate::tasks::Resource::IndexCpu,
        class: crate::tasks::Class::Chore,
        total: 0,
        writes_disk: true,
    };
    let active = crate::tasks::Active::start(&spec);
    let task = active.id();
    crate::tasks::set_subject(task, &path); // for the health pause's "on screen" (#976)
    let (cat2, dir) = (catalog.clone(), path.clone());
    let (files, reread) = tauri::async_runtime::spawn_blocking(move || {
        let skip = cat2.paths_with_dims(&dir).unwrap_or_default();
        let mut files = lib::exif_todo(&dir, &skip);
        // Photos with no size yet go first; a pass of nothing but re-reads waits behind the collection's other work (#1190)
        let sized = cat2.dims_under(&dir).unwrap_or_default();
        let has_size = |p: &std::path::PathBuf| sized.contains_key(&storylight_ingest::pathkey::key_from_path(p));
        files.sort_by_key(has_size);
        let reread = files.iter().all(has_size);
        (files, reread)
    })
    .await
    .map_err(|e| e.to_string())?;
    crate::tasks::set_total(task, files.len());
    crate::applog::proc(&format!("exif pass START: {label} ({} photos, queued per photo)", files.len()));
    let (store_cat, end_cat, dir) = (catalog.clone(), catalog, path.clone());
    let rx = crate::work::start_exif(
        &path,
        &files,
        task,
        reread,
        Box::new(move |read| store_exif(&store_cat, read)),
        Box::new(move || {
            // #165(a): put back capture times the grouping scan overwrote with its mtime guess; catalog only, no file reads.
            match end_cat.restore_exif_capture_times(&dir) {
                Ok(0) => {}
                Ok(k) => crate::applog::proc(&format!("restored {k} EXIF capture times under {dir}")),
                Err(e) => crate::applog::warn("proc", &format!("restore capture times failed: {e}")),
            }
            // the camera facts are tags too: put them in the search index's tags line (#697)
            crate::tag_index::refresh_under(&end_cat, &dir);
        }),
    );
    let n = rx.await.unwrap_or(0);
    active.finish("done");
    crate::applog::proc(&format!("exif pass DONE: {label} — {n} new in {:.0} ms (per photo)", t0.elapsed().as_secs_f64() * 1000.0));
    Ok(n)
}

/// Image-stats pass (#120 develop-state tags): store each frame's tone
/// measurement (exposure/contrast/clipping/chroma/colour balance, from its
/// 320 px thumbnail; `lib::ImageStats`) in the catalog. Incremental: a frame
/// whose stored stats are current is skipped, and one measured another way is
/// measured again. Queued on the work queue (#45 Phase B, B3a) and answered at
/// once with the task id: it reads the analysis record or the cached thumbnail,
/// and decodes only a frame with neither (measuring the rest of its analysis in
/// that decode, which the quality pass shares). The rows are stored when it ends.
#[tauri::command(async)]
pub async fn library_image_stats(cat: tauri::State<'_, CatalogState>, path: String) -> Result<u64, String> {
    let catalog = cat.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // Frames whose stored stats are current; one measured another way
        // (the 512 px stats image) is measured again, from its cached
        // thumbnail.
        let skip: std::collections::HashSet<String> = catalog
            .analysis_under(&path)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, _, stats)| stats.as_deref().is_some_and(lib::stats_json_is_current))
            .map(|(p, _, _)| p)
            .collect();
        crate::work::start_stats(catalog, &path, &skip)
    })
    .await
    .map_err(|e| e.to_string())
}

/// The bus fact a walk announces when it ends: `{ root, count, cancelled }`.
pub const COLLECTIONS_FOUND: &str = "library/collections.found";

/// Register every folder under `root` that holds photos, in the background (#324): a chore with a Tasks-panel row that
/// can be cancelled, collections marked `walked` (the mark #89 and #61 need to tell a walked folder from a deliberate one),
/// folders already registered left as they are. Ends by announcing [`COLLECTIONS_FOUND`] with the count. Returns the
/// task id.
pub fn start_walk(cat: std::sync::Arc<storylight_catalog::Catalog>, root: String) -> u64 {
    let spec = crate::tasks::Spec {
        kind: "library-walk",
        label: format!("Finding collections in {}", ing::pathkey::display_name(&root)),
        resource: crate::tasks::Resource::Io,
        class: crate::tasks::Class::Chore,
        total: 0,
        writes_disk: true,
    };
    crate::tasks::spawn_job_task(spec, move |task| {
        let cancel = storylight_pipeline::CancelFlag::default();
        crate::tasks::register_cancel(task, cancel.clone());
        let added = cat.walk_register(Path::new(&root), true, true, &|| cancel.is_set()).map_err(|e| anyhow::anyhow!("{e:#}"))?;
        let cancelled = cancel.is_set();
        crate::bus_bridge::publish(COLLECTIONS_FOUND, serde_json::json!({ "root": root, "count": added.len(), "cancelled": cancelled }));
        crate::applog::proc(&format!("library walk of {}: {} new collection(s){}", crate::applog::base(&root), added.len(), if cancelled { " (cancelled)" } else { "" }));
        if cancelled {
            return Err(anyhow::Error::new(storylight_pipeline::Cancelled));
        }
        Ok(format!("Found {} collection{}", added.len(), if added.len() == 1 { "" } else { "s" }))
    })
}

/// Who asked for a move to a new collection, and under which request: the history step carries both (#485).
pub(crate) struct MoveBy {
    pub actor: storylight_catalog::Actor,
    pub msg_id: String,
    /// The photos of the source the Filter hides, which stay (#1178).
    pub hidden: Vec<String>,
}

impl MoveBy {
    /// A person's move with an id of its own (what the tests and the old invoke used).
    pub fn user() -> Self {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        Self { actor: storylight_catalog::Actor::User, msg_id: format!("ui-move-{n}"), hidden: Vec::new() }
    }
}

/// The history step's label: "Move 3 photos to Birds" (#485), "Claude: ..." when the assistant asked.
pub(crate) fn move_label(n: usize, name: &str, actor: storylight_catalog::Actor) -> String {
    let l = format!("Move {n} photo{} to {name}", if n == 1 { "" } else { "s" });
    if actor == storylight_catalog::Actor::Assistant { format!("Claude: {l}") } else { l }
}

/// `photo.collection.set` without a `to`: move photos out of `source_path` into a brand-new collection the request names (#485). The photos'
/// flags, labels, edits and sidecars go with them. It waits for any earlier move out of the same source ([`take_turn`]), then
/// [`new_collection_from`] validates the names and chooses the folder and [`move_to_new_collection`] does the move and says why it is safe.
/// One undoable step in the library history: undo moves the files back and takes the new collection (and its folder, when it is empty) away.
pub(crate) fn new_collection_request(
    cat: &storylight_catalog::Catalog,
    source_path: &str,
    files: &[String],
    name: &str,
    by: &MoveBy,
) -> Result<lib::Collection, String> {
    let _turn = tauri::async_runtime::block_on(take_turn(source_path)); // released when the move ends: success, error or panic
    new_collection_from(cat, source_path, files, name, by)
}

/// The move itself, blocking, run once it is the source's turn (see
/// [`take_turn`]).
pub(crate) fn new_collection_from(
    cat: &storylight_catalog::Catalog,
    source_path: &str,
    files: &[String],
    name: &str,
    by: &MoveBy,
) -> Result<lib::Collection, String> {
    if files.is_empty() {
        return Err("No photos selected.".into());
    }
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the new collection a name.".into());
    }
    let settings = cat.settings();
    if settings.default_import().is_none() {
        return Err("Set a library folder first (Import \u{2192} the cog).".into());
    }
    // A move takes the originals out of their folder and writes a new one: not for photos read in place (#870)
    storylight_catalog::refuse_read_only_write(&settings, &source_path)?;

    let src = PathBuf::from(source_path);
    if !src.is_dir() {
        return Err(format!("Source collection is missing: {source_path}"));
    }

    // (1) Every entry must be a plain filename that exists in the source folder.
    // A path-bearing entry ("../other/x", "C:\\...") could read or write outside
    // the intended folders, so reject it outright.
    for f in files {
        let is_bare = Path::new(f).file_name().map(|n| n == f.as_str()).unwrap_or(false);
        if f.is_empty() || !is_bare || f.contains('/') || f.contains('\\') || f.contains("..") {
            return Err(format!("Refusing suspicious filename: {f:?}"));
        }
    }
    // Checked now, after the wait, not when the move was asked for: an earlier
    // move out of this folder may have taken some of these. They are left out
    // (the caller sees the shortfall in the new collection's count).
    let files: Vec<String> = files.iter().filter(|f| src.join(f).is_file()).cloned().collect();
    if files.is_empty() {
        return Err(
            "Nothing to move: those photos were already moved out of this collection by an earlier move.".into(),
        );
    }

    // Destination folder from the import template, dated by the earliest frame.
    let start = files
        .iter()
        .filter_map(|f| std::fs::metadata(src.join(f)).ok())
        .filter_map(|m| m.modified().ok())
        .map(chrono::DateTime::<chrono::Local>::from)
        .min()
        .map(|t| t.naive_local().format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    let dest = ing::destination_for(&settings, name, &start);

    // Guard against the destination being (or sitting inside) the source, and
    // against writing into a folder that already holds files.
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if canon(&dest) == canon(&src) {
        return Err("The new collection would be the same folder as the source.".into());
    }
    if dest.is_dir()
        && std::fs::read_dir(&dest)
            .map(|mut d| d.next().is_some())
            .unwrap_or(true)
    {
        return Err(format!("A non-empty folder already exists at {}", dest.display()));
    }
    let made_here = !dest.exists();
    std::fs::create_dir_all(&dest).map_err(err)?;

    let moved = move_to_new_collection(cat, &src, &dest, &files, name, &recycle, None, by);
    if moved.is_err() && made_here {
        // A failed move leaves no empty folder of the new collection's name (#486); `remove_dir` refuses one that holds anything.
        let _ = std::fs::remove_dir(&dest);
    }
    let (dest_str, orphaned) = moved?;

    let mut c = lib::describe_collection(&dest_str, name, None);
    if !orphaned.is_empty() {
        let originals = orphaned.iter().filter(|n| files.contains(n)).count();
        let sidecars = orphaned.len() - originals;
        let what = match (originals, sidecars) {
            (o, 0) => format!("{o} original(s)"),
            (0, s) => format!("{s} sidecar(s)"),
            (o, s) => format!("{o} original(s) and {s} sidecar(s)"),
        };
        c.name = format!("{name} (copied; {what} could not be removed from the source)");
    }
    Ok(c)
}

/// The steps of "New collection from N photos" once the destination is chosen and the names are validated: the same move
/// as `photo.collection.set` (commands/photo_collection.rs), which it is, so it is one undoable step in the library history.
/// It relocates a user's originals, so the worst case is a duplicate, never a loss: each file is copied and verified by hash
/// (or, on one volume, linked into place) before the catalog changes, the catalog changes before the source goes, and the
/// source then goes to the Recycle Bin (`recycler`, the shell's in the app), never for good (#55).
/// Returns the new collection's path and the files whose originals could not be sent to the bin.
fn move_to_new_collection(
    cat: &storylight_catalog::Catalog,
    src: &Path,
    dest: &Path,
    files: &[String],
    name: &str,
    recycler: &dyn Fn(&Path) -> Result<(), String>,
    same_volume: Option<bool>,
    by: &MoveBy,
) -> Result<(String, Vec<String>), String> {
    let (from, to) = (src.to_string_lossy().into_owned(), dest.to_string_lossy().into_owned());
    let msg_id = by.msg_id.as_str();
    let plan = crate::commands::photo_collection::Plan {
        from: &from,
        to: &to,
        files,
        hidden: &by.hidden,
        to_name: Some(name),
        actor: by.actor,
        label: move_label(files.len(), name, by.actor),
        msg_id,
    };
    let left = crate::commands::photo_collection::perform(cat, &plan, &crate::commands::photo_collection::Disk { recycler, same_volume })?;
    Ok((to, left))
}

/// One move out of a collection at a time, in the order they were asked for
/// (JW, 2026-08-30: "why can't we do both?"). Two overlapping moves would each
/// copy their photos in full, and the second would register bare copies and
/// then fail to remove originals the first had already taken, so the second
/// waits for the first rather than overlapping or being refused.
///
/// One `tokio::sync::Mutex` per source collection: it is FIFO-fair, and waiting
/// on it is an `await`, so a queued move holds no thread. A waiting move has not
/// started, so an app exit loses it without loss to any photo; `main.rs` logs
/// how many ([`queued_moves`]).
struct SourceQueue {
    lock: std::sync::Arc<tokio::sync::Mutex<()>>,
    /// Moves running or waiting on this source.
    count: std::sync::atomic::AtomicUsize,
}

static MOVE_QUEUES: std::sync::Mutex<Vec<(String, std::sync::Arc<SourceQueue>)>> = std::sync::Mutex::new(Vec::new());

/// This move's place in its source's queue: counted from the moment it asks,
/// and uncounted when it ends or is dropped while still waiting.
struct Place {
    key: String,
    queue: std::sync::Arc<SourceQueue>,
}

impl Drop for Place {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::SeqCst;
        let mut queues = MOVE_QUEUES.lock().unwrap_or_else(|e| e.into_inner());
        if self.queue.count.fetch_sub(1, SeqCst) == 1 {
            // Nobody running or waiting: forget the source.
            queues.retain(|(k, q)| !(*k == self.key && std::sync::Arc::ptr_eq(q, &self.queue)));
        }
    }
}

/// Holding it is having the source: dropping it serves the next move.
pub(crate) struct SourceMove {
    _guard: tokio::sync::OwnedMutexGuard<()>,
    _place: Place,
}

/// Wait for this source's turn.
pub(crate) async fn take_turn(path: &str) -> SourceMove {
    use std::sync::atomic::Ordering::SeqCst;
    let key = storylight_catalog::canon(path);
    let place = {
        let mut queues = MOVE_QUEUES.lock().unwrap_or_else(|e| e.into_inner());
        let queue = match queues.iter().find(|(k, _)| *k == key) {
            Some((_, q)) => q.clone(),
            None => {
                let q = std::sync::Arc::new(SourceQueue {
                    lock: std::sync::Arc::new(tokio::sync::Mutex::new(())),
                    count: std::sync::atomic::AtomicUsize::new(0),
                });
                queues.push((key.clone(), q.clone()));
                q
            }
        };
        queue.count.fetch_add(1, SeqCst); // counted before the wait, under the map lock
        Place { key, queue }
    };
    let guard = place.queue.lock.clone().lock_owned().await;
    SourceMove { _guard: guard, _place: place }
}

/// Moves out of `path`, running or waiting: what a request made now would
/// have ahead of it.
pub(crate) fn queued_ahead(path: &str) -> usize {
    let key = storylight_catalog::canon(path);
    let queues = MOVE_QUEUES.lock().unwrap_or_else(|e| e.into_inner());
    queues
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, q)| q.count.load(std::sync::atomic::Ordering::SeqCst))
        .unwrap_or(0)
}

/// Moves running or waiting, over every source. Closing the window while this
/// is not zero asks first (`main.rs`).
pub fn moves_in_progress() -> usize {
    let queues = MOVE_QUEUES.lock().unwrap_or_else(|e| e.into_inner());
    queues.iter().map(|(_, q)| q.count.load(std::sync::atomic::Ordering::SeqCst)).sum()
}

/// Moves waiting for an earlier one (not counting those running), over every
/// source. What an exit would drop.
pub fn queued_moves() -> usize {
    let queues = MOVE_QUEUES.lock().unwrap_or_else(|e| e.into_inner());
    queues.iter().map(|(_, q)| q.count.load(std::sync::atomic::Ordering::SeqCst).saturating_sub(1)).sum()
}

// "Reset to drafts" is a message now: the `stack.reset` request, received by
// `commands::stack::handle_reset`, which records every stack first so one undo
// brings the kept stacks back.

/// Files the decoder has refused, as lowercased absolute paths -> reason.
/// `path` scopes it to one collection; omitted (Home, which shows tiles from
/// many collections) returns the whole catalog. Keyed by full path, not
/// filename — the same filename recurs across shoots.
#[tauri::command(async)]
pub fn library_undecodable(
    cat: tauri::State<'_, CatalogState>,
    path: Option<String>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    match path {
        Some(p) => cat.0.decode_errors_under(&p).map_err(err),
        None => cat.0.decode_errors_all().map_err(err),
    }
}

/// Photos whose copy failed the background verify after an import (#565), as lowercased absolute
/// paths -> reason; `path` scopes it to one collection, `None` is the whole catalog (Home).
#[tauri::command(async)]
pub fn library_verify_failures(
    cat: tauri::State<'_, CatalogState>,
    path: Option<String>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    match path {
        Some(p) => cat.0.verify_failed_under(&p).map_err(err),
        None => cat.0.verify_failed_all().map_err(err),
    }
}

// Dismissing a photo's failed-copy badge is the row `library.verify.dismiss` (commands/saves.rs).

// An undecodable file is deleted as any photo is: the row photo.delete.run (commands/photo_delete.rs, #1048 4b), held 30 minutes with an undo.

/// Recycle Bin via the shell's file-operation API. `SHFileOperationW` wants a
/// double-NUL-terminated list, and `FOF_ALLOWUNDO` is what makes it a recycle
/// rather than a delete.
///
/// It never deletes for good (SPEC N-4): a card, a USB stick or a network share has no
/// Recycle Bin, so those are refused up front ([`recycle_refusal`]); `FOF_WANTNUKEWARNING`
/// partly overrides `FOF_NOCONFIRMATION`, so the shell asks nothing on a normal recycle (our
/// own dialog already did) but warns before it destroys a file it could not recycle on a
/// drive where the bin is off or full (#253). The catalog's path has forward slashes and the
/// shell wants native ones (#254).
fn recycle_flags() -> u16 {
    use windows::Win32::UI::Shell::{FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING};
    (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT).0 as u16
}

pub(crate) fn recycle(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{SHFileOperationW, FO_DELETE, SHFILEOPSTRUCTW};

    let native = native_path(path);
    if let Some(why) = recycle_refusal(&native, drive_type_of(&native)) {
        return Err(why);
    }
    let mut from: Vec<u16> = std::ffi::OsStr::new(&native).encode_wide().collect();
    from.push(0);
    from.push(0); // the list terminator, on top of the string's own NUL

    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE as u32,
        pFrom: windows::core::PCWSTR(from.as_ptr()),
        fFlags: recycle_flags(),
        ..Default::default()
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 {
        return Err(format!("shell error {rc}"));
    }
    if op.fAnyOperationsAborted.as_bool() {
        return Err("aborted".into());
    }
    Ok(())
}

/// The path with native separators: the catalog keeps forward slashes, which the shell's
/// file-operation API may not take.
fn native_path(path: &std::path::Path) -> String {
    storylight_catalog::pathkey::native(&path.to_string_lossy())
}

/// `GetDriveTypeW` for the drive a native path is on: 3 (fixed), 2 (removable), 4 (network),
/// 0 or 1 (unknown). A `\\server\share` path is a network share without asking.
fn drive_type_of(native: &str) -> u32 {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    if native.starts_with("\\\\") {
        return 4;
    }
    let root: String = native.chars().take(2).chain("\\".chars()).collect();
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) }
}

/// Why this file must not go to the shell's recycle call, if it must not: only a fixed drive
/// has a Recycle Bin to hold it, and the shell takes at most 259 characters.
fn recycle_refusal(native: &str, drive_type: u32) -> Option<String> {
    const DRIVE_FIXED: u32 = 3;
    if drive_type != DRIVE_FIXED {
        return Some("this drive (a card, a USB stick or a network share) has no Recycle Bin, and Storylight never deletes a file for good; delete it in File Explorer if you want it gone".into());
    }
    if native.chars().count() >= 260 {
        return Some("the path is too long for the Recycle Bin (260 characters or more)".into());
    }
    None
}

#[cfg(test)]
mod leaves_tests {
    /// #1070 A3: a per-folder read for "the folder this photo is in" is asked with the photo; the location module cuts the path.
    #[test]
    fn the_folder_of_a_photo_is_read_by_the_backend() {
        assert_eq!(super::folder_for(None, Some("D:\\Shoots\\A\\IMG_1.CR3".into())).unwrap(), "D:/Shoots/A");
        assert_eq!(super::folder_for(Some("x".into()), Some("y".into())).unwrap(), "x", "a dir wins");
        assert!(super::folder_for(None, None).is_err());
    }

    /// #1070 A3: every reply type that carries a place also carries what a screen shows of it (the platform's form, the last part), so the page never cuts a path.
    /// Each entry is a source file, the text that opens the reply type there, and the keys it must have (a field name, or a quoted JSON key for a reply built as a
    /// value). THE LIST GROWS BY HAND: a new reply type that carries a place joins it, with its keys, in the sha that adds the type.
    #[test]
    fn every_reply_type_that_carries_a_place_also_carries_its_shown_and_leaf() {
        const LIB: &str = include_str!("../../../crates/library/src/lib.rs");
        const PRIVACY: &str = include_str!("privacy.rs");
        const CMDS: &str = include_str!("library_cmds.rs");
        const LANDING: &str = include_str!("landing.rs");
        const INGEST: &str = include_str!("ingest_cmds.rs");
        const HDR: &str = include_str!("commands/hdr.rs");
        let list: &[(&str, &str, &str, &[&str])] = &[
            ("library Collection", LIB, "pub struct Collection {", &["pub shown:", "pub leaf:"]),
            ("PrivacyHit", PRIVACY, "pub struct PrivacyHit {", &["pub collection_shown:", "pub collection_leaf:", "pub member_path:", "pub member_paths:"]),
            ("PrivacyInfo", PRIVACY, "pub struct PrivacyInfo {", &["pub archived_from_leaf:", "pub sensitive_from_leaf:"]),
            ("StackCard", CMDS, "pub struct StackCard {", &["pub sample_leaves:"]),
            ("photo.added payload", LANDING, "pub fn added_payload(", &["\"leaves\":"]),
            ("ingest://verified", INGEST, "bad_leaves", &["bad_leaves"]),
            ("hdr.merge.get", HDR, "fn answer_of(", &["file_leaf"]),
        ];
        for (name, src, opens, keys) in list {
            let at = src.find(opens).unwrap_or_else(|| panic!("{name}: \"{opens}\" is not in its source any more"));
            let body = &src[at..src.len().min(at + 6000)];
            for k in *keys {
                assert!(body.contains(k), "{name} carries a place and must carry {k}");
            }
        }
    }

    /// #1070 A3: Welcome's stack tile names each sample frame, so the page never splits a path to find the anchor.
    #[test]
    fn a_stack_card_names_its_sample_frames() {
        let sample = vec!["D:/Shoots/A/IMG_1.CR3".to_string(), "D:/Shoots/A/IMG_2.CR3".to_string()];
        assert_eq!(super::leaves_of(&sample), vec!["IMG_1.CR3".to_string(), "IMG_2.CR3".to_string()]);
        assert!(super::leaves_of(&[]).is_empty());
    }
}

#[cfg(test)]
mod media_file_tests {
    use super::*;

    /// #415: the scan lists photos by name first and stats only those; a folder named like a photo, a sidecar and a
    /// note are not listed, and a photo is.
    #[test]
    fn only_a_photo_file_is_a_media_file() {
        let dir = std::env::temp_dir().join(format!("sl-media-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder.cr3")).unwrap();
        for f in ["IMG_1.CR3", "IMG_1.xmp", "notes.txt"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        assert!(is_media_file(&dir.join("IMG_1.CR3")));
        assert!(!is_media_file(&dir.join("IMG_1.xmp")) && !is_media_file(&dir.join("notes.txt")));
        assert!(!is_media_file(&dir.join("folder.cr3")), "a folder with a photo's name is not a photo");
        assert!(!is_media_file(&dir.join("missing.CR3")));
        let cat = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap().0;
        assert_eq!(media_files(&cat, &dir.to_string_lossy(), &Default::default()), ["IMG_1.CR3"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod recycle_tests {
    use super::*;

    /// #253, #254: a bin-less drive and an over-long path are refused, never deleted; the catalog's
    /// slashes become the shell's backslashes.
    #[test]
    fn recycle_refuses_a_drive_without_a_bin_and_a_long_path_and_uses_native_slashes() {
        // Undo (the bin), no prompt on a normal recycle, a warning before any permanent destroy, no progress box.
        assert_eq!(recycle_flags(), 0x0040 | 0x0010 | 0x4000 | 0x0004, "FOF_ALLOWUNDO | NOCONFIRMATION | WANTNUKEWARNING | SILENT");
        assert_eq!(native_path(std::path::Path::new("E:/Photos/a.cr3")), "E:\\Photos\\a.cr3");
        assert!(recycle_refusal("E:\\Photos\\a.cr3", 3).is_none());
        for kind in [0, 1, 2, 4, 5] {
            assert!(recycle_refusal("E:\\Photos\\a.cr3", kind).is_some(), "drive type {kind} must be refused");
        }
        assert_eq!(drive_type_of("\\\\nas\\photos\\a.cr3"), 4, "a share is a network drive");
        let long = format!("C:\\{}", "a".repeat(260));
        assert!(recycle_refusal(&long, 3).unwrap().contains("too long"));
    }
}

#[cfg(test)]
mod spread_tests {
    use super::spread_indices;

    /// LIB-76: the sample reaches the end of the folder, is never longer than asked or than the folder, and has no repeats.
    #[test]
    fn a_sample_is_spread_over_the_whole_folder_first_and_last_included() {
        assert_eq!(spread_indices(10, 4), vec![0, 3, 6, 9]);
        assert_eq!(spread_indices(3, 6), vec![0, 1, 2], "a small folder gives all it has");
        assert_eq!(spread_indices(1, 6), vec![0]);
        assert_eq!(spread_indices(7, 1), vec![3], "one wanted is the middle one");
        assert_eq!(spread_indices(0, 6), Vec::<usize>::new());
        let big = spread_indices(1500, 20);
        assert_eq!((big.len(), big[0], *big.last().unwrap()), (20, 0, 1499));
        assert!(big.windows(2).all(|w| w[0] < w[1]));
    }
}

#[cfg(test)]
mod stacking_marker_tests {
    use super::*;

    /// Removes a test's folder when it goes out of scope (declared before the
    /// catalog, so the catalog's file is closed first), then lets go of the
    /// cache folder inside it.
    struct TempRoot(std::path::PathBuf, #[allow(dead_code)] storylight_ingest::localdata::LocalDataRedirect);
    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A folder of two small textured JPEGs and its catalog, with the caches
    /// in a folder of the test's own.
    fn setup(name: &str) -> (TempRoot, storylight_catalog::Catalog, std::path::PathBuf, String) {
        let root = std::env::temp_dir().join(format!("sl-groupdone-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let dir = root.join("shoot");
        std::fs::create_dir_all(&dir).unwrap();
        for (i, f) in ["a.jpg", "b.jpg"].iter().enumerate() {
            image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, (i * 90) as u8]))
                .save(dir.join(f))
                .unwrap();
        }
        let (cat, _) = storylight_catalog::Catalog::open_at(&root.join("catalog.slcat"), None).unwrap();
        let path = dir.to_string_lossy().into_owned();
        cat.collection_add(&path, "shoot", "registered").unwrap();
        (TempRoot(root, cache), cat, dir, path)
    }

    /// #1031 sha 3: the later pass on open runs on a collection's first open and not on its second, and again when the rule's version moves on.
    #[test]
    fn the_subject_merge_is_due_on_the_first_open_and_not_the_second() {
        let (_root, cat, _dir, path) = setup("merge-on-open");
        assert!(subject_merge_due(&cat, &path), "never run: due");
        subject_merge_mark(&cat, &path);
        assert!(!subject_merge_due(&cat, &path), "run once: not due on the second open");
        cat.meta_set(&merge_mark_key(&path), "0").unwrap();
        assert!(subject_merge_due(&cat, &path), "a mark of another version: due again");
        // the open starts it once: a second open while it runs starts no second
        let cat = Arc::new(cat);
        MERGE_ON_OPEN.lock().unwrap().push(pathkey_of(&path));
        subject_merge_on_open(cat.clone(), path.clone());
        assert!(subject_merge_due(&cat, &path), "an open while it runs starts nothing");
        MERGE_ON_OPEN.lock().unwrap().clear();
        // the thread's pass lets an offline collection go without a mark (its next open does it)
        cat.meta_set(&merge_mark_key(&path), "0").unwrap();
        open_pass(cat.clone(), path.clone(), true, || {});
        assert!(subject_merge_due(&cat, &path), "an offline collection is let go without a mark");
        // a due open returns at once: no disk check before the spawn (a sleeping network share would stall the open's reply); its own thread then runs the pass
        let t = std::time::Instant::now();
        subject_merge_on_open(cat.clone(), path.clone());
        assert!(t.elapsed() < std::time::Duration::from_millis(100), "a due open returns at once: {:?}", t.elapsed());
        let key = pathkey_of(&path);
        assert!((0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            !MERGE_ON_OPEN.lock().unwrap().contains(&key)
        }), "the pass ended and let go of the collection");
    }

    /// The app's own scan path on a real bracketed shoot: HDR WP2's "the app was not
    /// run" check. Photos are only read; the catalog and every cache are the test's
    /// own. Set `STORYLIGHT_LIVE_SUNRISE` to the folder (a real shoot:
    /// 40 sets of 3 raws and a camera JPG, files numbered in fours from 5811).
    #[test]
    #[ignore = "needs a real bracketed shoot: STORYLIGHT_LIVE_SUNRISE=<folder>"]
    fn a_real_bracketed_shoot_scans_whole_and_reopens_the_same() {
        let Ok(shoot) = std::env::var("STORYLIGHT_LIVE_SUNRISE") else { panic!("STORYLIGHT_LIVE_SUNRISE is not set") };
        let root = std::env::temp_dir().join(format!("sl-live-sunrise-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let (cat, _) = storylight_catalog::Catalog::open_at(&root.join("catalog.slcat"), None).unwrap();
        cat.collection_add(&shoot, "Sunrise", "registered").unwrap();

        let t = std::time::Instant::now();
        let scanned = scan_now(&cat, &shoot, None).expect("the scan");
        eprintln!("scan_now: {} stacks in {:.1}s", scanned.len(), t.elapsed().as_secs_f64());
        let opened = read_stacks(&cat, &shoot).expect("reopen");

        let key = |gs: &[lib::Grouping]| gs.iter().map(|g| g.frames.iter().map(|f| f.filename.clone()).collect::<Vec<_>>()).collect::<Vec<_>>();
        assert_eq!(key(&scanned), key(&opened), "a reopened collection shows the stacks the scan returned");

        // Every set of four files (3 raws + the camera's JPG) is in one stack.
        let stack_of = |name: &str| opened.iter().position(|g| g.frames.iter().any(|f| f.filename.eq_ignore_ascii_case(name)));
        let mut sets = 0;
        for first in (5811..).step_by(4).take(40) {
            let names = [format!("_T1A{first}.CR3"), format!("_T1A{}.CR3", first + 1), format!("_T1A{}.CR3", first + 2), format!("_T1A{}.JPG", first + 3)];
            let homes: std::collections::BTreeSet<_> = names.iter().filter_map(|n| stack_of(n)).collect();
            assert_eq!(homes.len(), 1, "set {first} is split across stacks: {homes:?}");
            sets += 1;
        }
        eprintln!("{sets} sets whole, in {} stacks", opened.len());

        // Frames read back from the catalog carry both times; the capture time is the
        // EXIF one, the mtime is kept for thumbnail versions.
        let frames: Vec<&lib::Frame> = opened.iter().flat_map(|g| g.frames.iter()).collect();
        assert!(frames.iter().all(|f| f.mtime > 0), "every frame has its mtime for thumbnail versions");
        let differing = frames.iter().filter(|f| f.mtime != f.epoch).count();
        eprintln!("{differing} of {} frames have a capture time that is not their mtime", frames.len());
        assert!(differing > 0, "capture time is not just the mtime");
        let sorted = opened.iter().all(|g| g.frames.windows(2).all(|w| w[0].epoch <= w[1].epoch));
        assert!(sorted, "frames in a stack are in capture order");
        drop((cat, cache));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A scan of the whole folder.
    fn scan_all(cat: &storylight_catalog::Catalog, path: &str, incremental: bool) {
        let skip = if incremental { cat.entered_files(path).unwrap() } else { Default::default() };
        let attempted = media_files(cat, path, &skip);
        let mut groupings = lib::scan_collection(path, lib::StackingParams::default()).unwrap();
        for g in &mut groupings {
            g.frames.retain(|f| !skip.contains(&f.filename.to_ascii_lowercase()));
        }
        groupings.retain(|g| !g.frames.is_empty());
        let (_, stored) = persist_and_read(cat, path, groupings, &attempted, incremental);
        assert!(stored);
    }

    /// JW, 2026-08-29: grouping is complete when every photo has an entry; a
    /// complete folder isn't scanned again until a photo arrives.
    #[test]
    fn a_finished_grouping_is_not_scanned_again_until_a_photo_arrives() {
        let (_root, cat, dir, path) = setup("finished");
        assert!(completed_stacking(&cat, &path).is_none(), "never grouped: scan");
        scan_all(&cat, &path, false);
        let stacks = completed_stacking(&cat, &path).expect("complete: no scan");
        assert_eq!(stacks.iter().map(|g| g.frames.len()).sum::<usize>(), 2);

        // A new photo has no entry, so scan again.
        image::RgbImage::from_pixel(64, 48, image::Rgb([200, 10, 10])).save(dir.join("c.jpg")).unwrap();
        assert!(completed_stacking(&cat, &path).is_none(), "a photo added: scan");
        scan_all(&cat, &path, true);
        assert!(completed_stacking(&cat, &path).is_some(), "grouped again: complete");
    }

    /// #859: a photo removed from Storylight is still a file in the folder. The scan leaves it out of the groupings it returns and saves, adds
    /// no row for it, and completes with the others; an explicit import of it (photo_add) brings it back.
    #[test]
    fn a_scan_leaves_out_a_photo_removed_from_storylight_and_an_import_brings_it_back() {
        let (_root, cat, _dir, path) = setup("excluded");
        scan_all(&cat, &path, false);
        let a = storylight_catalog::pathkey::canon(&storylight_catalog::pathkey::join(&storylight_catalog::pathkey::canon_keep_case(&path), "a.jpg"));
        let coll = storylight_catalog::pathkey::canon_keep_case(&path);
        cat.transaction(|tx| {
            storylight_catalog::Op::RemoveFiles { collection: coll.clone(), files: vec!["a.jpg".into()], exclude: true }.apply(
                tx,
                &storylight_catalog::ops::By { actor: storylight_catalog::Actor::User, seq: storylight_catalog::SeqId::next() },
            )
        })
        .unwrap();
        let result = scan_now(&cat, &path, None).unwrap();
        let names: Vec<String> = result.iter().flat_map(|g| g.frames.iter().map(|f| f.filename.clone())).collect();
        assert!(!names.iter().any(|n| n.eq_ignore_ascii_case("a.jpg")), "the scan lists no removed photo: {names:?}");
        assert!(names.iter().any(|n| n.eq_ignore_ascii_case("b.jpg")), "and the others: {names:?}");
        assert!(!cat.entered_files(&path).unwrap().contains("a.jpg"), "it has no place in the catalog");
        assert!(completed_stacking(&cat, &path).is_some(), "the folder still counts as grouped");
        // a rescan again completes
        scan_now(&cat, &path, None).unwrap();
        // an explicit import brings it back
        cat.photo_add(&[(a, 1_700_000_000)]).unwrap();
        let again = scan_now(&cat, &path, None).unwrap();
        assert!(again.iter().flat_map(|g| g.frames.iter()).any(|f| f.filename.eq_ignore_ascii_case("a.jpg")), "an explicit import brings it back");
    }

    /// A file that arrives while a scan runs (an import still copying) gets no
    /// entry from that scan, so the next visit groups it (JW's question).
    #[test]
    fn a_photo_arriving_mid_scan_is_left_for_the_next_scan() {
        let (_root, cat, dir, path) = setup("midscan");
        let attempted = media_files(&cat, &path, &Default::default());
        let groupings = lib::scan_collection(&path, lib::StackingParams::default()).unwrap();
        // c.jpg lands after the listing, before the scan's stacks are saved.
        image::RgbImage::from_pixel(64, 48, image::Rgb([200, 10, 10])).save(dir.join("c.jpg")).unwrap();
        persist_and_read(&cat, &path, groupings, &attempted, false);
        assert!(!cat.entered_files(&path).unwrap().contains("c.jpg"), "c.jpg wasn't grouped");
        assert!(completed_stacking(&cat, &path).is_none(), "so the next visit scans");
    }

    /// A file the scan couldn't fingerprint still gets an entry (loose), so its
    /// folder counts as complete instead of being scanned on every open.
    #[test]
    fn a_file_the_scan_could_not_read_still_counts_as_grouped() {
        let (_root, cat, dir, path) = setup("unreadable");
        std::fs::write(dir.join("broken.jpg"), b"not a jpeg").unwrap();
        scan_all(&cat, &path, false);
        assert!(cat.entered_files(&path).unwrap().contains("broken.jpg"));
        assert!(completed_stacking(&cat, &path).is_some(), "complete despite the broken file");
    }

    /// JW, 2026-08-29: a stack made from the partial results takes in the rest
    /// of its cluster when the scan finishes; a stack from before the scan
    /// doesn't grow.
    #[test]
    fn a_stack_made_mid_scan_takes_in_the_rest_of_its_cluster() {
        let (_root, cat, dir, path) = setup("grow");
        image::RgbImage::from_pixel(64, 48, image::Rgb([200, 10, 10])).save(dir.join("c.jpg")).unwrap();
        let user = storylight_catalog::Actor::User;
        let canon = storylight_catalog::pathkey::canon_keep_case(&path);
        // A stack from before the scan holds c.jpg; the user stacks a.jpg mid-scan.
        let old = cat
            .transaction(|tx| tx.update_stack(None, Some(&["c.jpg".to_string()]), user, Some(&canon)))
            .unwrap()
            .unwrap();
        let before: std::collections::HashSet<String> = [old.clone()].into();
        let new = cat
            .transaction(|tx| tx.update_stack(None, Some(&["a.jpg".to_string()]), user, Some(&canon)))
            .unwrap()
            .unwrap();
        let clusters = vec![vec!["a.jpg".to_string(), "b.jpg".to_string(), "c.jpg".to_string()]];
        grow_stacks_made_mid_scan(&cat, &path, &before, &clusters);
        let files = |u: &str| cat.stacks_of(&path).unwrap().into_iter().find(|p| p.uuid == u).unwrap().files;
        assert_eq!(files(&new), ["a.jpg", "b.jpg"], "the mid-scan stack took in b.jpg, not the placed c.jpg");
        assert_eq!(files(&old), ["c.jpg"], "the older stack is unchanged");
    }

    fn grouping(start: &str, uuid: Option<&str>, file: &str) -> lib::Grouping {
        lib::Grouping {
            key: file.into(),
            anchor_file: file.into(),
            start: start.into(),
            end: start.into(),
            count: 1,
            name: None,
            seed: 0,
            is_stack: false,
            uuid: uuid.map(str::to_string),
            frames: vec![frame_of("e:/shoot", file, None, None)],
        }
    }

    fn order(gs: &[lib::Grouping]) -> Vec<String> {
        gs.iter().map(|g| g.anchor_file.clone()).collect()
    }

    /// Nothing placed: capture order, with photos grouping hasn't handled yet
    /// at the end (JW's fallback).
    #[test]
    fn unplaced_groupings_show_by_capture_time_and_ungrouped_photos_last() {
        let gs = vec![
            grouping("2026-01-01 10:00:03", None, "c.jpg"),
            grouping("2026-01-01 10:00:01", Some("p1"), "a.jpg"),
            grouping("2026-01-01 10:00:02", None, "b.jpg"),
        ];
        let entered: std::collections::HashSet<String> = ["c.jpg".to_string()].into();
        assert_eq!(order(&arrange(gs, &[], &entered)), ["a.jpg", "c.jpg", "b.jpg"], "b.jpg has no entry: last");
    }

    /// Placed groupings keep their positions; one never placed (a new stack)
    /// comes after them (JW: new stacks get appended).
    #[test]
    fn placed_groupings_keep_their_order_and_new_ones_are_appended() {
        use storylight_catalog::Element;
        let gs = vec![
            grouping("2026-01-01 10:00:01", Some("p1"), "a.jpg"),
            grouping("2026-01-01 10:00:02", Some("p2"), "b.jpg"),
            grouping("2026-01-01 10:00:03", Some("p3"), "c.jpg"),
            grouping("2026-01-01 10:00:04", Some("p4"), "d.jpg"),
        ];
        // The user put c first, then a, then d; b was never placed.
        let positions = vec![
            (Element::Stack("p3".into()), Some(1024)),
            (Element::Stack("p1".into()), Some(2048)),
            (Element::Stack("p4".into()), Some(3072)),
            (Element::Stack("p2".into()), None),
        ];
        let out = arrange(gs, &positions, &Default::default());
        assert_eq!(order(&out), ["c.jpg", "a.jpg", "d.jpg", "b.jpg"], "b was never placed: after the placed ones");
    }

    /// Growing a stack made mid-scan keeps the user's Keep: the draft flag is
    /// read inside the write, not before it (review of 47e99c8 #1).
    #[test]
    fn growing_a_stack_keeps_a_keep_made_meanwhile() {
        let (_root, cat, _dir, path) = setup("grow-keep");
        let canon = storylight_catalog::pathkey::canon_keep_case(&path);
        let algo = storylight_catalog::Actor::Algorithm;
        let user = storylight_catalog::Actor::User;
        let p = cat
            .transaction(|tx| tx.update_stack(None, Some(&["a.jpg".to_string()]), algo, Some(&canon)))
            .unwrap()
            .unwrap();
        // The user keeps it: same members, now kept.
        cat.transaction(|tx| tx.update_stack(Some(&p), Some(&["a.jpg".to_string()]), user, None)).unwrap();
        grow_stacks_made_mid_scan(&cat, &path, &Default::default(), &[vec!["a.jpg".into(), "b.jpg".into()]]);
        let stack = cat.stacks_of(&path).unwrap().into_iter().find(|x| x.uuid == p).unwrap();
        assert_eq!(stack.files, ["a.jpg", "b.jpg"], "it grew");
        assert!(!stack.draft, "and is still kept");
    }

    /// A dissolved stack's photos are loose, so they stay apart: grouping is
    /// still complete (JW: dissolving sticks).
    #[test]
    fn a_dissolved_stack_stays_dissolved() {
        let (_root, cat, _dir, path) = setup("dissolve");
        scan_all(&cat, &path, false);
        let stacks = cat.stacks_of(&path).unwrap();
        for p in &stacks {
            cat.transaction(|tx| tx.update_stack(Some(&p.uuid), None, storylight_catalog::Actor::User, None).map(|_| ()))
                .unwrap();
        }
        assert!(cat.stacks_of(&path).unwrap().is_empty(), "no stacks left");
        assert_eq!(cat.entered_files(&path).unwrap().len(), 2, "both photos still placed");
        let shown = completed_stacking(&cat, &path).expect("still complete: no regrouping");
        assert_eq!(shown.len(), 2, "two loose photos, shown as two singles");
    }
}
/// What the catalog holds about one photo, in the shape the analysis report
/// wants. A path with no catalog row gives the empty record.
pub(crate) fn stored_facts(cat: &storylight_catalog::Catalog, path: &str) -> lib::presenter::Stored {
    let Some(file) = storylight_ingest::location::File::parse(path).ok() else { return Default::default() }; // text that is no place is no photo row
    let Ok(Some(rec)) = cat.photo_record(&file) else { return Default::default() };
    lib::presenter::Stored {
        flag: rec.flag,
        label: rec.label,
        captured_at: rec.captured_at,
        exif: rec.exif_json.and_then(|j| serde_json::from_str(&j).ok()),
        stats: rec.stats_json.and_then(|j| serde_json::from_str(&j).ok()),
        decode_error: rec.decode_error,
        tag_corrections: tag_corrections_of(cat, path),
    }
}

/// One photo's hand corrections of its tags (#691), in the shape [`lib::tags::FrameTags::corrected`] takes. A catalog read
/// that fails is no corrections (the tags are then the analysis's own).
pub(crate) fn tag_corrections_of(cat: &storylight_catalog::Catalog, path: &str) -> lib::tags::TagCorrections {
    corrections_from(storylight_ingest::location::File::parse(path).ok().and_then(|f| cat.tag_edits_of(&f).ok()).unwrap_or_default())
}

/// The corrections among a photo's stored edits.
pub(crate) fn corrections_from(edits: std::collections::BTreeMap<String, storylight_catalog::TagEdit>) -> lib::tags::TagCorrections {
    let mut c = lib::tags::TagCorrections::default();
    for (tag, edit) in edits {
        match edit {
            storylight_catalog::TagEdit::Add => c.add.push(tag),
            storylight_catalog::TagEdit::Remove => c.remove.push(tag),
        }
    }
    c
}

/// Everything measured or derived about one frame, grouped into sections (the
/// Analysis view; crates/library/src/presenter.rs). Reads the stored
/// measurements and decodes the frame's preview at most once, only when one is
/// missing, so it runs on the blocking pool.
#[tauri::command]
pub async fn photo_analysis(cat: tauri::State<'_, CatalogState>, path: String) -> Result<lib::presenter::Report, String> {
    let catalog = cat.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let stored = stored_facts(&catalog, &path);
        lib::presenter::photo_report(&path, stored)
    })
    .await
    .map_err(err)
}

#[cfg(test)]
mod new_collection_tests {
    use super::*;
    use storylight_catalog::{Actor, Catalog, NewDraftStack, SeqId};

    struct TempRoot(std::path::PathBuf);
    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A source folder of three raws, sidecars for the first two (the first
    /// spelled in another case), and a catalog holding their state.
    fn setup(name: &str) -> (TempRoot, Catalog, std::path::PathBuf, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("sl-newcoll-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("shoot");
        let dest = root.join("moved");
        std::fs::create_dir_all(&src).unwrap();
        for (i, f) in ["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0003.CR3"].iter().enumerate() {
            std::fs::write(src.join(f), vec![i as u8 + 1; 4096]).unwrap();
        }
        std::fs::write(src.join("img_0001.xmp"), b"<x:xmpmeta>one</x:xmpmeta>").unwrap();
        std::fs::write(src.join("IMG_0002.xmp"), b"<x:xmpmeta>two</x:xmpmeta>").unwrap();
        let (cat, _) = Catalog::open_at(&root.join("catalog.slcat"), None).unwrap();
        let sp = src.to_string_lossy().into_owned();
        cat.collection_add(&sp, "Shoot", "registered").unwrap();
        cat.replace_draft_stacks(
            &sp,
            &[NewDraftStack { name: None, files: ["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0003.CR3"].map(String::from).to_vec() }],
        )
        .unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&src.join("IMG_0001.CR3").to_string_lossy()).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        cat.develop_set(&src.join("IMG_0001.CR3").to_string_lossy(), r#"{"exposure":0.5}"#).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        (TempRoot(root), cat, src, dest)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn two() -> Vec<String> {
        vec!["IMG_0001.CR3".to_string(), "IMG_0002.CR3".to_string()]
    }

    /// The shell's Recycle Bin stand-in: the file moves into `<root>/bin` (a delete would not keep it).
    fn to_bin(root: &Path) -> impl Fn(&Path) -> Result<(), String> + '_ {
        move |p: &Path| {
            let bin = root.join("bin");
            std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
            std::fs::rename(p, bin.join(p.file_name().unwrap())).map_err(|e| e.to_string())
        }
    }

    /// #485: "Move photos to a new collection" from the UI is one step in the library history, so one undo puts the photos, their
    /// sidecars and their flags back in the source and takes the collection it made out of the library; redo makes it again.
    #[test]
    fn a_move_to_a_new_collection_is_undone_in_one_step_and_the_new_collection_goes() {
        let (root, cat, src, dest) = setup("undo485");
        let bin = to_bin(&root.0);
        let key = |d: &Path, f: &str| storylight_catalog::pathkey::canon(&d.join(f).to_string_lossy());
        let steps = || cat.history_list("library", 50).unwrap().len();
        let before = steps();
        move_to_new_collection(&cat, &src, &dest, &two(), "Moved", &bin, Some(true), &MoveBy::user()).unwrap();
        assert_eq!(steps(), before + 1, "the move is one history step");
        assert_eq!(names(&src), vec!["IMG_0003.CR3"]);
        assert!(cat.collections().unwrap().iter().any(|c| storylight_catalog::pathkey::canon(&c.0) == storylight_catalog::pathkey::canon(&dest.to_string_lossy())), "the new collection is registered");

        let disk = crate::commands::photo_collection::Disk { recycler: &bin, same_volume: Some(true) };
        let e = cat.transaction(|tx| tx.history_undo_next("library")).unwrap().unwrap();
        let m = crate::commands::photo_collection::step_disk(&e, false, &disk).unwrap();
        crate::commands::history::step(&cat, "library", false, Actor::User).unwrap();
        assert!(m.finish(&disk).is_empty());
        assert_eq!(names(&src), vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "IMG_0003.CR3", "img_0001.xmp"], "photos and sidecars are back");
        assert!(names(&dest).is_empty(), "nothing is left in the new folder");
        assert_eq!(cat.transaction(|tx| tx.flag_of(&storylight_ingest::location::File::parse(&src.join("IMG_0001.CR3").to_string_lossy()).unwrap())).unwrap(), 1, "the pick is back at the old path");
        assert!(!cat.collections().unwrap().iter().any(|c| storylight_catalog::pathkey::canon(&c.0) == storylight_catalog::pathkey::canon(&dest.to_string_lossy())), "the collection the move made is gone from the library");
        let _ = key;
    }

    // --- #485: "Move to a new collection" is a bus request (`photo.collection.set` with a name and no `to`) -----------------------------------
    // A temp library only: the source, the library root and the new folder are all under the test's own temp dir.

    fn request_world(name: &str) -> (TempRoot, Catalog, std::path::PathBuf) {
        let (root, cat, src, _dest) = setup(name);
        let mut s = cat.settings();
        s.folders = Some(vec![storylight_ingest::MediaResource::at(root.0.join("library").to_string_lossy())]);
        cat.save_settings(&s).unwrap();
        (root, cat, src)
    }

    fn send(cat: &Catalog, topic: &str, payload: serde_json::Value) -> Result<serde_json::Value, String> {
        crate::commands::execute(crate::commands::find(topic).unwrap(), cat, storylight_bus::bus(), &storylight_bus::Message::backend(topic, payload))
    }

    /// #486 (4): a move that fails leaves no empty folder of the new collection's name behind.
    #[cfg(windows)]
    #[test]
    fn a_failed_move_does_not_leave_the_new_collections_empty_folder() {
        use std::os::windows::fs::OpenOptionsExt;
        let (root, cat, src) = request_world("fail486");
        // A file another program holds open with no sharing: it cannot be moved, so the whole move is put back.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(src.join("IMG_0002.CR3")).unwrap();
        let r = send(&cat, "photo.collection.set", serde_json::json!({ "from": src.to_string_lossy(), "files": two(), "name": "Birds" }));
        assert!(r.is_err(), "the move must fail while a file is held: {r:?}");
        drop(held);
        assert_eq!(names(&src), vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "IMG_0003.CR3", "img_0001.xmp"], "everything is back in the source");
        let library = root.0.join("library");
        let left = walk_dirs(&library);
        assert!(!left.iter().any(|p| p.ends_with("Birds")), "the failed move's folder is not left behind: {left:?}");
        // and a retry, now the file is free, goes through
        let r = send(&cat, "photo.collection.set", serde_json::json!({ "from": src.to_string_lossy(), "files": two(), "name": "Birds" }));
        assert!(r.is_ok(), "{r:?}");
    }

    /// Every folder under `dir`, by its path relative to it.
    fn walk_dirs(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                if e.path().is_dir() {
                    out.push(e.path().strip_prefix(dir).unwrap().to_string_lossy().into_owned());
                    stack.push(e.path());
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn the_request_makes_the_collection_as_one_labelled_step_and_undo_and_redo_round_trip() {
        let (_root, cat, src) = request_world("req485");
        let r = send(&cat, "photo.collection.set", serde_json::json!({ "from": src.to_string_lossy(), "files": two(), "name": "Birds" })).unwrap();
        let new_dir = PathBuf::from(r["to"].as_str().unwrap());
        assert_eq!((r["count"].as_u64(), r["name"].as_str()), (Some(2), Some("Birds")), "{r}");
        assert!(new_dir.is_dir() && new_dir.ends_with("Birds"), "the folder the import template chose: {}", new_dir.display());
        assert_eq!(names(&new_dir), vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "img_0001.xmp"], "photos and their sidecars moved");
        assert_eq!(names(&src), vec!["IMG_0003.CR3"]);
        let steps = cat.history_list("library", 10).unwrap();
        assert_eq!(steps.first().map(|h| h.label.as_str()), Some("Move 2 photos to Birds"), "one step, labelled for the person");
        assert!(cat.collections().unwrap().iter().any(|c| storylight_catalog::pathkey::canon(&c.0) == storylight_catalog::pathkey::canon(&new_dir.to_string_lossy())), "the new collection is registered");

        let u = send(&cat, "history.undo", serde_json::json!({ "scope": "library" })).unwrap();
        assert_eq!(u["status"], "applied", "{u}");
        assert_eq!(names(&src), vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "IMG_0003.CR3", "img_0001.xmp"], "everything is back, sidecars too");
        assert!(!new_dir.exists(), "the new folder is empty afterwards, so it goes");
        assert!(!cat.collections().unwrap().iter().any(|c| storylight_catalog::pathkey::canon(&c.0) == storylight_catalog::pathkey::canon(&new_dir.to_string_lossy())), "and the collection with it");

        let d = send(&cat, "history.redo", serde_json::json!({ "scope": "library" })).unwrap();
        assert_eq!(d["status"], "applied", "{d}");
        assert_eq!(names(&new_dir), vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "img_0001.xmp"], "redo makes the folder again and moves them again");
        assert_eq!(names(&src), vec!["IMG_0003.CR3"]);
    }

    /// #1178: the app's own way, a NEW collection: a stack goes along with its name, also when the Filter hides one of it.
    #[test]
    fn a_stack_goes_to_the_new_collection_under_its_name() {
        let (_root, cat, src) = request_world("stack1178");
        let sp = storylight_catalog::pathkey::canon_keep_case(&src.to_string_lossy());
        let all = ["IMG_0001.CR3".to_string(), "IMG_0002.CR3".to_string(), "IMG_0003.CR3".to_string()];
        for (i, f) in all.iter().enumerate() {
            let p = storylight_catalog::pathkey::canon(&src.join(f).to_string_lossy());
            cat.transaction(|tx| tx.load_image(&p, Some(1_700_000_000 + i as i64))).unwrap();
        }
        cat.stack_create(&sp, &all, Some("Herons")).unwrap();
        let r = send(&cat, "photo.collection.set", serde_json::json!({ "from": sp, "files": two(), "hidden": ["IMG_0003.CR3"], "name": "Birds" })).unwrap();
        let there = cat.stacks_for(&storylight_catalog::pathkey::canon_keep_case(r["to"].as_str().unwrap())).unwrap();
        assert_eq!(there.iter().map(|s| (s.name.as_deref(), s.files.len())).collect::<Vec<_>>(), vec![(Some("Herons"), 2)]);
        assert!(cat.stacks_for(&sp).unwrap().is_empty(), "the one hidden photo left is a single");
        let u = send(&cat, "history.undo", serde_json::json!({ "scope": "library" })).unwrap();
        assert_eq!(u["status"], "applied", "{u}");
        let back = cat.stacks_for(&sp).unwrap();
        assert_eq!(back.iter().map(|s| (s.name.as_deref(), s.files.len())).collect::<Vec<_>>(), vec![(Some("Herons"), 3)]);
    }

    #[test]
    fn an_undo_leaves_a_new_folder_that_something_else_is_in_and_refuses_a_file_that_changed_or_went_naming_it() {
        let (_root, cat, src) = request_world("undo485b");
        let sp = src.to_string_lossy().into_owned();
        let r = send(&cat, "photo.collection.set", serde_json::json!({ "from": sp, "files": two(), "name": "Keepers" })).unwrap();
        let new_dir = PathBuf::from(r["to"].as_str().unwrap());
        // a file that arrived in the new folder later keeps the folder (and is left alone)
        std::fs::write(new_dir.join("later.txt"), b"mine").unwrap();
        let u = send(&cat, "history.undo", serde_json::json!({ "scope": "library" })).unwrap();
        assert_eq!(u["status"], "applied", "{u}");
        assert_eq!(names(&new_dir), vec!["later.txt"], "the folder stays, with only what is not the move's");
        let d = send(&cat, "history.redo", serde_json::json!({ "scope": "library" })).unwrap();
        assert_eq!(d["status"], "applied", "{d}");

        // a moved file that changed since: the undo is refused, names it, and nothing moves
        let hist = cat.history_list("library", 20).unwrap().len();
        let mut bytes = std::fs::read(new_dir.join("IMG_0001.CR3")).unwrap();
        bytes.push(9);
        std::fs::write(new_dir.join("IMG_0001.CR3"), &bytes).unwrap();
        let u = send(&cat, "history.undo", serde_json::json!({ "scope": "library" })).unwrap();
        assert_eq!(u["status"], "refused", "{u}");
        assert!(u["why"].as_str().unwrap().contains("IMG_0001.CR3"), "it names the file: {u}");
        assert_eq!(names(&src), vec!["IMG_0003.CR3"], "nothing went back");
        assert_eq!(names(&new_dir).len(), 5, "everything is still in the new collection (and later.txt)");
        assert_eq!(cat.history_list("library", 20).unwrap().len(), hist, "the step is still there to try again");

        // a moved file that is gone: the same
        std::fs::remove_file(new_dir.join("IMG_0001.CR3")).unwrap();
        let u = send(&cat, "history.undo", serde_json::json!({ "scope": "library" })).unwrap();
        assert_eq!(u["status"], "refused", "{u}");
        assert!(u["why"].as_str().unwrap().contains("IMG_0001.CR3"), "{u}");
        assert_eq!(names(&src), vec!["IMG_0003.CR3"], "nothing moved");
    }

    #[test]
    fn a_move_out_of_or_into_an_overflow_collection_is_refused_by_the_request() {
        let (root, cat, src) = request_world("over485");
        let m = root.0.join("M").join("media");
        let trip = m.join("1999").join("Trip");
        std::fs::create_dir_all(&trip).unwrap();
        std::fs::write(trip.join("o.CR3"), b"overflow raw").unwrap();
        let mut s = cat.settings();
        s.folders.get_or_insert_with(Vec::new).push(storylight_ingest::MediaResource::read_only_at(storylight_catalog::pathkey::canon_keep_case(&m.to_string_lossy())));
        cat.save_settings(&s).unwrap();
        cat.collection_add(&storylight_catalog::pathkey::canon_keep_case(&trip.to_string_lossy()), "Trip", "registered").unwrap();
        let e = send(&cat, "photo.collection.set", serde_json::json!({ "from": trip.to_string_lossy(), "files": ["o.CR3"], "name": "Taken" })).unwrap_err();
        assert!(e.contains("read in place"), "{e}");
        let e = send(&cat, "photo.collection.set", serde_json::json!({ "from": trip.to_string_lossy(), "files": ["o.CR3"], "to": src.to_string_lossy() })).unwrap_err();
        assert!(e.contains("read in place"), "out of Overflow into a collection: {e}");
        let e = send(&cat, "photo.collection.set", serde_json::json!({ "from": src.to_string_lossy(), "files": ["IMG_0001.CR3"], "to": trip.to_string_lossy() })).unwrap_err();
        assert!(e.contains("read in place"), "into Overflow: {e}");
        assert!(trip.join("o.CR3").exists() && src.join("IMG_0001.CR3").exists(), "nothing moved");
    }

    /// #55: a move never deletes an original for good: what leaves the source is in the bin, byte for byte, and a drive
    /// with no bin leaves both copies and says so.
    #[test]
    fn the_source_originals_go_to_the_bin_and_a_drive_with_no_bin_keeps_both_copies() {
        let (root, cat, src, dest) = setup("bin");
        let before = std::fs::read(src.join("IMG_0001.CR3")).unwrap();
        let (_, orphaned) = move_to_new_collection(&cat, &src, &dest, &two(), "Moved", &to_bin(&root.0), Some(false), &MoveBy::user()).unwrap();
        assert!(orphaned.is_empty());
        assert_eq!(names(&root.0.join("bin")), vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "img_0001.xmp"], "the originals and their sidecars are in the bin");
        assert_eq!(std::fs::read(root.0.join("bin").join("IMG_0001.CR3")).unwrap(), before, "the binned original is whole");
        assert_eq!(std::fs::read(dest.join("IMG_0001.CR3")).unwrap(), before, "and the copy matches it");

        // a drive with no bin: the recycler refuses; both copies stay, the files are named, no sidecar is touched
        let (root, cat, src, dest) = setup("nobin");
        let refuse = |_: &Path| -> Result<(), String> { Err("this drive has no Recycle Bin".into()) };
        let (_, orphaned) = move_to_new_collection(&cat, &src, &dest, &two(), "Moved", &refuse, Some(false), &MoveBy::user()).unwrap();
        assert_eq!(orphaned, two(), "both originals are reported as still in the source");
        assert_eq!(names(&src), vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "IMG_0003.CR3", "img_0001.xmp"], "nothing left the source");
        assert_eq!(names(&dest), vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "img_0001.xmp"], "the verified copies are there");
        assert!(!root.0.join("bin").exists());
    }

    #[test]
    fn the_move_takes_sidecars_and_catalog_state_with_the_photos() {
        let (_root, cat, src, dest) = setup("takes");
        let (dest_str, orphaned) = move_to_new_collection(&cat, &src, &dest, &two(), "Moved", &to_bin(&_root.0), Some(false), &MoveBy::user()).unwrap();
        assert!(orphaned.is_empty());
        assert_eq!(names(&dest), vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "img_0001.xmp"]);
        assert_eq!(names(&src), vec!["IMG_0003.CR3"], "photos and their sidecars left the source");
        assert_eq!(std::fs::read(dest.join("img_0001.xmp")).unwrap(), b"<x:xmpmeta>one</x:xmpmeta>");
        assert_eq!(cat.photo_flag_label(&dest.join("IMG_0001.CR3").to_string_lossy()).unwrap().0, 1, "the pick came along");
        assert!(cat.develop_get(&dest.join("IMG_0001.CR3").to_string_lossy()).unwrap().is_some(), "the edit came along");
        assert_eq!(cat.stacks_of(&src.to_string_lossy()).unwrap()[0].files, vec!["IMG_0003.CR3".to_string()]);
        assert!(!dest_str.is_empty());
    }

    /// #315: moving photos to a new collection took their thumbnails with the
    /// old path; the new paths started cold and every tile was decoded again.
    #[test]
    fn the_move_carries_the_photos_thumbnails_to_the_new_paths() {
        let (root, cat, src, dest) = setup("thumbs");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.0.join("cache"));
        let key = |dir: &Path, f: &str| storylight_ingest::pathkey::from_path(&dir.join(f));
        storylight_ingest::thumbnail_cache_put(&key(&src, "IMG_0001.CR3"), 320, b"one");
        storylight_ingest::thumbnail_cache_put(&key(&src, "IMG_0002.CR3"), 320, b"two");
        storylight_ingest::thumbnail_cache_put(&key(&src, "IMG_0003.CR3"), 320, b"three");
        move_to_new_collection(&cat, &src, &dest, &two(), "Moved", &to_bin(&root.0), Some(false), &MoveBy::user()).unwrap();
        let at = |f: &str| storylight_ingest::thumbnail_cache_try(&key(&dest, f), 320);
        assert_eq!(at("IMG_0001.CR3").as_deref(), Some(&b"one"[..]), "the moved photo kept its thumbnail");
        assert_eq!(at("IMG_0002.CR3").as_deref(), Some(&b"two"[..]));
        assert!(at("IMG_0003.CR3").is_none(), "a photo that stayed has nothing at the new folder");
    }

    #[test]
    fn a_failed_catalog_step_undoes_the_copies_and_leaves_the_source_whole() {
        let (_root, cat, src, dest) = setup("fails");
        // A photo row already at one of the new paths makes the catalog step fail.
        cat.set_flag(&storylight_ingest::location::File::parse(&dest.join("IMG_0002.CR3").to_string_lossy()).unwrap(), -1, Actor::User, SeqId::next()).unwrap();
        let r = move_to_new_collection(&cat, &src, &dest, &two(), "Moved", &to_bin(&_root.0), Some(false), &MoveBy::user());
        assert!(r.is_err(), "the clash must fail the move");
        assert!(names(&dest).is_empty(), "verified copies and sidecars were removed: {:?}", names(&dest));
        assert_eq!(
            names(&src),
            vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0002.xmp", "IMG_0003.CR3", "img_0001.xmp"],
            "nothing left the source"
        );
    }

    #[test]
    fn a_jpeg_does_not_take_the_raws_sidecar() {
        let (_root, cat, src, dest) = setup("jpeg");
        std::fs::write(src.join("IMG_0001.JPG"), vec![9u8; 2048]).unwrap();
        // Only the JPEG moves; the raw (the sidecar's owner) stays.
        move_to_new_collection(&cat, &src, &dest, &["IMG_0001.JPG".to_string()], "Moved", &to_bin(&_root.0), Some(false), &MoveBy::user()).unwrap();
        assert_eq!(names(&dest), vec!["IMG_0001.JPG"]);
        assert!(src.join("img_0001.xmp").exists(), "the raw's sidecar stays with the raw");
    }
    /// Run a move as the request does (`new_collection_request`: wait for the source's turn, then move) on a thread of its own and hand back
    /// its result.
    fn spawn_move(
        cat: &std::sync::Arc<Catalog>,
        src: &Path,
        files: &[&str],
        name: &str,
    ) -> std::sync::mpsc::Receiver<Result<lib::Collection, String>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (cat, src, name) = (cat.clone(), src.to_string_lossy().into_owned(), name.to_string());
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        std::thread::spawn(move || {
            let _ = tx.send(new_collection_request(&cat, &src, &files, &name, &MoveBy::user()));
        });
        rx
    }

    /// A catalog with a library root, so a move can choose its folder.
    fn queue_setup(name: &str) -> (TempRoot, std::sync::Arc<Catalog>, std::path::PathBuf) {
        let (root, cat, src, _dest) = setup(name);
        let mut s = cat.settings();
        s.folders = Some(vec![storylight_ingest::MediaResource::at(root.0.join("library").to_string_lossy())]);
        cat.save_settings(&s).unwrap();
        (root, std::sync::Arc::new(cat), src)
    }

    fn wait_until(what: &str, f: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !f() {
            assert!(t.elapsed() < std::time::Duration::from_secs(10), "timed out waiting for {what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_second_move_waits_for_the_first_and_then_runs() {
        let (_root, cat, src) = queue_setup("queue");
        let path = src.to_string_lossy().into_owned();
        let first = tauri::async_runtime::block_on(take_turn(&path)); // the first move, mid-flight
        let second = spawn_move(&cat, &src, &["IMG_0002.CR3"], "Second");
        wait_until("the second move to queue", || queued_ahead(&path) == 2);
        assert_eq!(queued_ahead(&path), 2, "a request made now would have the running move and the waiting one ahead of it");
        assert!(
            second.recv_timeout(std::time::Duration::from_millis(300)).is_err(),
            "the second move must not run (or be refused) while the first holds the source"
        );
        assert!(src.join("IMG_0002.CR3").exists(), "nothing of the second has moved yet");
        drop(first);
        let c = second.recv_timeout(std::time::Duration::from_secs(10)).expect("it runs once the first is over").unwrap();
        assert_eq!(c.count, 1);
        assert!(!src.join("IMG_0002.CR3").exists(), "its photo left the source");
        assert_eq!(queued_ahead(&path), 0, "the source is forgotten once nobody waits");
    }

    #[test]
    fn a_queued_move_drops_what_the_move_before_it_took() {
        let (_root, cat, src) = queue_setup("queue-gone");
        let path = src.to_string_lossy().into_owned();
        let first = tauri::async_runtime::block_on(take_turn(&path));
        let second = spawn_move(&cat, &src, &["IMG_0001.CR3", "IMG_0002.CR3"], "Rest");
        wait_until("the second move to queue", || queued_ahead(&path) == 2);
        std::fs::remove_file(src.join("IMG_0001.CR3")).unwrap(); // what the first move took
        drop(first);
        let c = second.recv_timeout(std::time::Duration::from_secs(10)).unwrap().expect("the rest still moves");
        assert_eq!(c.count, 1, "only the photo still there was moved");
    }

    #[test]
    fn a_queued_move_with_nothing_left_makes_no_folder() {
        let (root, cat, src) = queue_setup("queue-none");
        let path = src.to_string_lossy().into_owned();
        let first = tauri::async_runtime::block_on(take_turn(&path));
        let second = spawn_move(&cat, &src, &["IMG_0001.CR3"], "Nothing");
        wait_until("the second move to queue", || queued_ahead(&path) == 2);
        std::fs::remove_file(src.join("IMG_0001.CR3")).unwrap();
        drop(first);
        let e = second.recv_timeout(std::time::Duration::from_secs(10)).unwrap().unwrap_err();
        assert!(e.contains("already moved"), "{e}");
        assert!(!root.0.join("library").exists(), "no destination folder was created");
    }

    #[test]
    fn moves_out_of_one_collection_run_one_at_a_time_in_order() {
        let (_root, _cat, src, _dest) = setup("order");
        let path = src.to_string_lossy().into_owned();
        let running = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
        let first = tauri::async_runtime::block_on(take_turn(&path));
        let mut joins = Vec::new();
        for n in 1..=3usize {
            let (p, running, seen) = (path.clone(), running.clone(), seen.clone());
            joins.push(tauri::async_runtime::spawn(async move {
                let _turn = take_turn(&p).await;
                assert_eq!(running.fetch_add(1, std::sync::atomic::Ordering::SeqCst), 0, "two moves ran at the same time");
                seen.lock().unwrap().push(n);
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                running.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }));
            wait_until("it to queue", || queued_ahead(&path) == n + 1); // so the order of arrival is known
            assert!(queued_moves() >= n, "the exit log counts the waiting moves");
        }
        drop(first);
        for j in joins {
            tauri::async_runtime::block_on(j).unwrap();
        }
        assert_eq!(*seen.lock().unwrap(), vec![1, 2, 3], "first come, first served");
        assert_eq!(queued_ahead(&path), 0, "the source is forgotten once nobody waits");
        // A different source is not held up by this one.
        let held = tauri::async_runtime::block_on(take_turn(&path));
        let other = tauri::async_runtime::block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), take_turn("E:/some/other/collection")).await
        });
        assert!(other.is_ok(), "another source took its turn at once");
        drop(held);
    }

    #[test]
    fn moves_in_progress_counts_the_running_and_the_waiting() {
        let (_root, _cat, src, _dest) = setup("in-progress");
        let path = src.to_string_lossy().into_owned();
        // The queues are process-wide and the other queue tests run beside this
        // one, so the total is only bounded below by this source's own moves (a
        // `before` sample is wrong the moment another test ends).
        let first = tauri::async_runtime::block_on(take_turn(&path));
        assert_eq!(queued_ahead(&path), 1);
        assert!(moves_in_progress() >= queued_ahead(&path), "a running move counts in the total");
        let p = path.clone();
        let waiting = tauri::async_runtime::spawn(async move { take_turn(&p).await });
        wait_until("the second move to queue", || queued_ahead(&path) == 2);
        assert_eq!(queued_ahead(&path), 2, "the waiting move counts for its source");
        assert!(moves_in_progress() >= queued_ahead(&path), "a waiting move counts in the total");
        drop(first);
        let second = tauri::async_runtime::block_on(waiting).unwrap();
        drop(second);
        wait_until("both to finish", || queued_ahead(&path) == 0);
    }

    #[test]
    fn a_move_dropped_while_waiting_does_not_hold_up_the_next() {
        let (_root, _cat, src, _dest) = setup("dropped");
        let path = src.to_string_lossy().into_owned();
        let first = tauri::async_runtime::block_on(take_turn(&path));
        let p = path.clone();
        let abandoned = tauri::async_runtime::spawn(async move { take_turn(&p).await });
        wait_until("it to queue", || queued_ahead(&path) == 2);
        abandoned.abort();
        wait_until("the abandoned move to leave the count", || queued_ahead(&path) == 1);
        drop(first);
        let next = tauri::async_runtime::block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), take_turn(&path)).await
        });
        assert!(next.is_ok(), "a move cancelled while waiting must not strand the ones behind it");
    }

    /// An original that cannot be removed (a viewer has it open) keeps its
    /// sidecar: the sidecar belongs to the photo that is still there.
    #[cfg(windows)]
    #[test]
    fn a_sidecar_is_removed_only_with_its_photo() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_root, cat, src, dest) = setup("owner");
        // Readable, but not deletable.
        let _hold = std::fs::OpenOptions::new().read(true).share_mode(1).open(src.join("IMG_0001.CR3")).unwrap();
        let (_, orphaned) = move_to_new_collection(&cat, &src, &dest, &two(), "Moved", &to_bin(&_root.0), Some(false), &MoveBy::user()).unwrap();
        assert_eq!(orphaned, vec!["IMG_0001.CR3".to_string()]);
        assert!(src.join("img_0001.xmp").exists(), "the sidecar of the photo that stayed stays");
        assert!(!src.join("IMG_0002.xmp").exists(), "the other photo left, and so did its sidecar");
    }

    /// After frames move out of a stack, the scan that follows keeps what is left
    /// of the stack as a stack.
    #[test]
    fn a_scan_after_a_move_keeps_the_rest_of_the_stack() {
        let root = std::env::temp_dir().join(format!("sl-scandrafts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        let dir = root.join("shoot");
        let dest = root.join("moved");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        let twin = image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, 20]));
        let other = image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(255 - x * 3) as u8, (x + y) as u8, 200]));
        for f in ["a.jpg", "b.jpg", "c.jpg"] {
            twin.save(dir.join(f)).unwrap();
        }
        other.save(dir.join("d.jpg")).unwrap();
        let (cat, _) = Catalog::open_at(&root.join("catalog.slcat"), None).unwrap();
        // As the UI passes it: forward slashes.
        let path = dir.to_string_lossy().replace('\\', "/");
        cat.collection_add(&path, "shoot", "registered").unwrap();
        let drafts = |c: &Catalog| -> Vec<Vec<String>> {
            c.stacks_of(&path).unwrap().into_iter().filter(|p| p.draft).map(|p| p.files).collect()
        };

        scan_now(&cat, &path, None).unwrap();
        assert_eq!(drafts(&cat).iter().map(|d| d.len()).max(), Some(3), "the twins form one stack of three: {:?}", drafts(&cat));

        move_to_new_collection(&cat, &dir, &dest, &["c.jpg".to_string()], "Moved", &to_bin(&root), Some(false), &MoveBy::user()).unwrap();
        scan_now(&cat, &path, None).unwrap();
        let after = drafts(&cat);
        assert_eq!(after.iter().map(|d| d.len()).max(), Some(2), "a and b are still a stack: {after:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod seed_fact_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// #256: the read behind `library_open` (the first paint, and every reload after an undo, a recycle or a stack
    /// fact) never parses a sidecar; only the seed does.
    #[test]
    fn opening_the_stacks_reads_no_sidecar() {
        let root = std::env::temp_dir().join(format!("sl-open-noseed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let shoot = root.join("Shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let media = shoot.join("IMG_000.CR3");
        std::fs::write(&media, b"raw").unwrap();
        storylight_catalog::xmp::write_sidecar(
            &media,
            &storylight_catalog::xmp::SidecarState { flag: 1, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None },
        )
        .unwrap();
        let dir = shoot.to_string_lossy().into_owned();
        let flags = |c: &storylight_catalog::Catalog| c.flags_under(&dir).unwrap().values().copied().collect::<Vec<i8>>();

        open_stacks(&cat, &dir).unwrap();
        assert!(flags(&cat).is_empty(), "opening the stacks did not seed the sidecar's pick: {:?}", flags(&cat));
        seed_sidecars(&cat, &dir);
        assert_eq!(flags(&cat), vec![1], "the seed does");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #871: a Print shows the collection's picks first, then spread photos, at most five, no photo twice, none from outside the folder.
    #[test]
    fn a_print_shows_the_picks_first_then_photos_spread_across_the_shoot_and_never_more_than_five() {
        let root = std::env::temp_dir().join(format!("sl-print-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let shoot = root.join("Shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        for i in 0..12 {
            let m = shoot.join(format!("IMG_{i:03}.CR3"));
            std::fs::write(&m, b"raw").unwrap();
            let flag = if i == 7 { 1 } else { 0 };
            storylight_catalog::xmp::write_sidecar(&m, &storylight_catalog::xmp::SidecarState { flag, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None }).unwrap();
        }
        let dir = shoot.to_string_lossy().into_owned();
        open_stacks(&cat, &dir).unwrap();
        seed_sidecars(&cat, &dir);
        let print = print_photos(&cat, &dir);
        assert_eq!(print.len(), 5, "{print:?}");
        assert!(print[0].ends_with("img_007.cr3"), "the pick comes first: {print:?}");
        assert_eq!(print.iter().collect::<std::collections::HashSet<_>>().len(), 5, "no photo twice: {print:?}");
        assert!(print.iter().all(|p| p.contains("/shoot/")), "{print:?}");
        assert!(print_photos(&cat, &root.join("Nowhere").to_string_lossy()).is_empty(), "a folder with nothing in the catalog has no print");
        let all = collection_photos(&cat, &dir);
        assert_eq!(all.len(), 12, "the Photos view lists every photo: {all:?}");
        assert!(all.iter().all(|(p, n)| p.ends_with(&n.to_lowercase())), "path and file name go together: {all:?}");
        assert!(collection_photos(&cat, &root.join("Nowhere").to_string_lossy()).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The seed now lands a moment AFTER the first paint: a flag the user presses in that moment is newer than the
    /// sidecar on disk (it is written behind), and the seed must not take the sidecar's older word over it.
    #[test]
    fn a_flag_pressed_between_the_first_paint_and_the_seed_is_not_overwritten_by_it() {
        let root = std::env::temp_dir().join(format!("sl-seed-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let shoot = root.join("Shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let (a, b) = (shoot.join("IMG_000.CR3"), shoot.join("IMG_001.CR3"));
        for m in [&a, &b] {
            std::fs::write(m, b"raw").unwrap();
            // Lightroom's pick, on disk before the window opened
            storylight_catalog::xmp::write_sidecar(
                m,
                &storylight_catalog::xmp::SidecarState { flag: 1, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None },
            )
            .unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(1100)); // the sidecars are older than what follows
        let dir = shoot.to_string_lossy().into_owned();
        open_stacks(&cat, &dir).unwrap(); // the first paint
        // the user rejects one photo before the seed has run
        cat.set_flag(&storylight_ingest::location::File::parse(&a.to_string_lossy()).unwrap(), -1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
        seed_sidecars(&cat, &dir);
        let flags = cat.flags_under(&dir).unwrap();
        let flag_of = |p: &std::path::Path| flags.get(&storylight_catalog::canon(&p.to_string_lossy())).copied();
        assert_eq!(flag_of(&a), Some(-1), "the reject pressed after the paint stands: {flags:?}");
        assert_eq!(flag_of(&b), Some(1), "the photo nobody touched takes Lightroom's pick");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// XMP-22: the flags a sidecar seed changes are announced like any other flag change.
    #[test]
    fn seeding_sidecars_publishes_one_fact_for_the_flags_it_changed() {
        let root = std::env::temp_dir().join(format!("sl-seed-fact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let shoot = root.join("Shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let mut keys = Vec::new();
        for (i, flag) in [1i8, -1].into_iter().enumerate() {
            let media = shoot.join(format!("IMG_00{i}.CR3"));
            std::fs::write(&media, b"raw").unwrap();
            storylight_catalog::xmp::write_sidecar(
                &media,
                &storylight_catalog::xmp::SidecarState { flag, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None },
            )
            .unwrap();
            keys.push(storylight_catalog::canon(&media.to_string_lossy()));
        }

        let seen: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
        let sink = seen.clone();
        let _sub = storylight_bus::bus().subscribe(storylight_bus::Filter::exact("photo.flag.changed"), move |m| {
            if m.payload["by"].as_str().is_some_and(|b| b.starts_with("sidecar-")) {
                sink.lock().unwrap().push(m.payload.clone());
            }
        });
        seed_sidecars(&cat, &shoot.to_string_lossy());

        // The bus delivers off-thread: wait for this seed's fact.
        let mine_now = || -> Vec<serde_json::Value> {
            seen.lock()
                .unwrap()
                .iter()
                .filter(|p| p["changes"].as_array().is_some_and(|c| c.iter().any(|c| keys.iter().any(|k| c["path"] == *k))))
                .cloned()
                .collect()
        };
        // Up to 20 s: it returns the moment the fact arrives, and under load the bus (one dispatcher for every test in this process) can
        // be slow to deliver (#702: 3 s was not always enough).
        for _ in 0..1000 {
            if !mine_now().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mine = mine_now();
        assert_eq!(mine.len(), 1, "one fact for the whole seed: {mine:?}");
        let fact = &mine[0];
        assert_eq!(fact["actor"], "user");
        let mut after: Vec<(String, i64)> = fact["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| keys.iter().any(|k| c["path"] == *k))
            .map(|c| (c["path"].as_str().unwrap().to_string(), c["after"].as_i64().unwrap()))
            .collect();
        after.sort();
        assert_eq!(after, vec![(keys[0].clone(), 1), (keys[1].clone(), -1)]);

        // Seeding the same sidecars again changes nothing, so announces nothing.
        // (counting only this shoot's photos: the bus is shared by every test in the process, and another test's sidecar fact
        // arriving in the wait below is not this seed's news)
        let before = mine_now().len();
        seed_sidecars(&cat, &shoot.to_string_lossy());
        std::thread::sleep(std::time::Duration::from_millis(300)); // long enough for a fact to arrive, if one were sent
        assert_eq!(mine_now().len(), before, "a second seed is not news");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod path_spelling_tests {
    use super::*;

    /// A collection's path reaches the backend spelled several ways; every key
    /// derived from it must agree (#214, LIB-14).
    #[test]
    fn the_scan_mailbox_key_ignores_slashes_case_and_a_trailing_slash() {
        let spellings = [r"E:\Photography\Übung\Shoot", "e:/photography/Übung/shoot", "E:/Photography/Übung/Shoot/", r"e:\PHOTOGRAPHY\Übung\shoot\"];
        let first = pathkey_of(spellings[0]);
        for sp in spellings {
            assert_eq!(pathkey_of(sp), first, "for {sp:?}");
        }
    }

    /// LIB-138: a drive root or a share root has no last component and used to be refused
    /// ("Folder has no name").
    #[test]
    fn a_drive_root_or_share_root_is_registered_under_its_own_name() {
        assert_eq!(ing::pathkey::display_name(r"E:\Photos\Shoot"), "Shoot");
        assert_eq!(ing::pathkey::display_name(r"E:\"), "E:");
        assert_eq!(ing::pathkey::display_name("E:/"), "E:");
        assert!(!ing::pathkey::display_name(r"\server\photos").is_empty());
        assert!(std::path::Path::new(r"E:\").file_name().is_none(), "why the old file_name() lookup refused it");
    }

    #[test]
    fn a_described_collection_carries_the_canonical_keep_case_path() {
        let dir = std::env::temp_dir().join(format!("sl-describe-canon-{}", std::process::id())).join("Shoot Day");
        std::fs::create_dir_all(&dir).unwrap();
        // The backslashed spelling Import hands over, with a trailing separator.
        let backslashed = format!("{}\\", dir.to_string_lossy().replace('/', "\\"));
        let c = describe_canonical(&backslashed).unwrap();
        assert!(!c.path.contains('\\'), "forward slashes only: {}", c.path);
        assert!(!c.path.ends_with('/'), "no trailing separator: {}", c.path);
        assert!(c.path.ends_with("/Shoot Day"), "the case is kept: {}", c.path);
        assert_eq!(c.name, "Shoot Day");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}

#[cfg(test)]
mod describe_known_tests {
    use super::*;

    /// #313: opening a collection from Home, Import or a restart described it by its
    /// folder name with no cover, dropping the name it was renamed to and its pin.
    #[test]
    fn home_samples_never_show_a_dng_while_the_folder_has_another_kind() {
        let entry = |name: &str, mtime: i64| lib::MediaEntry { path: PathBuf::from(format!("C:/shoot/{name}")), size: 1, mtime: Some(mtime) };
        let mixed: Vec<lib::MediaEntry> = (0..12).map(|i| entry(&format!("f{i:02}.{}", if i % 3 == 0 { "dng" } else { "cr3" }), 100 + i * 1000)).collect();
        let no_dng = |v: &[String]| !v.is_empty() && v.iter().all(|p| !p.to_ascii_lowercase().ends_with(".dng"));
        assert!(no_dng(&sample_frames(&mixed, 6)), "the collection tile's samples: {:?}", sample_frames(&mixed, 6));
        assert!(no_dng(&scene_samples(&mixed, 4, 120)), "the scene nominees: {:?}", scene_samples(&mixed, 4, 120));
        let only: Vec<lib::MediaEntry> = (0..4).map(|i| entry(&format!("d{i}.DNG"), 100 + i * 1000)).collect();
        assert_eq!(sample_frames(&only, 6).len(), 4, "a folder of DNGs only still has samples");
        assert!(!scene_samples(&only, 4, 120).is_empty());
        // a stack's sample on Home
        let names: Vec<String> = ["a.dng", "b.cr3", "c.DNG", "d.jpg"].iter().map(|s| s.to_string()).collect();
        assert_eq!(non_dng_names(&names), vec![&names[1], &names[3]]);
        let all: Vec<String> = ["a.dng", "b.DNG"].iter().map(|s| s.to_string()).collect();
        assert_eq!(non_dng_names(&all).len(), 2, "all DNG: all of them");
    }

    #[test]
    fn a_registered_collection_keeps_its_display_name_and_cover() {
        let root = std::env::temp_dir().join(format!("sl-describe-known-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("Zoo");
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let path = dir.to_string_lossy().replace('\\', "/");
        cat.collection_add(&path, "Zoo with Mia", "registered").unwrap();
        cat.collection_set_cover(&path, Some(&format!("{path}/pin.cr3"))).unwrap();

        // The backslashed spelling Import hands over.
        let c = describe_known(&cat, &path.replace('/', "\\")).unwrap();
        assert_eq!(c.name, "Zoo with Mia");
        assert_eq!(c.cover.as_deref(), Some(format!("{path}/pin.cr3").as_str()));
        assert!(c.path.ends_with("/Zoo") && !c.path.contains('\\'), "{}", c.path);

        let other = root.join("Plain");
        std::fs::create_dir_all(&other).unwrap();
        let c = describe_known(&cat, &other.to_string_lossy()).unwrap();
        assert_eq!(c.name, "Plain", "an unregistered folder keeps its folder name");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod tile_dates_tests {
    use super::*;
    use storylight_catalog::{Catalog, ExifRow};

    const NOV_2023: i64 = 1_700_000_000;
    const SEP_2020: i64 = 1_600_000_000;

    /// Two collections under `Parent`: `Old` shot in 2020 but copied last (newest
    /// file time), `New` shot in 2023 but copied first; both 4000x6000 (portrait).
    fn catalog(test: &str) -> (std::path::PathBuf, Catalog, String) {
        let root = std::env::temp_dir().join(format!("sl-tile-dates-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let parent = root.join("Parent").to_string_lossy().replace('\\', "/");
        std::fs::create_dir_all(&root).unwrap();
        let (cat, _) = Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let mut rows = Vec::new();
        for (name, shot, copied) in [("Old", SEP_2020, 2_000_000_000u64), ("New", NOV_2023, 1_900_000_000u64)] {
            let dir = format!("{parent}/{name}");
            std::fs::create_dir_all(&dir).unwrap();
            let file = format!("{dir}/a.cr3");
            let f = std::fs::File::create(&file).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(copied)).unwrap();
            cat.collection_add(&dir, name, "registered").unwrap();
            rows.push(ExifRow { path: file, model: None, exif_json: None, captured_at: Some(shot), width: Some(4000), height: Some(6000) });
        }
        cat.set_exif_rows(&rows).unwrap();
        (root, cat, parent)
    }

    /// #307: the library root and the strip of child tiles showed the copy dates
    /// and sorted by them; Welcome and the collection header showed the shoot's.
    #[test]
    fn the_library_root_dates_and_sorts_by_the_shoot_not_the_copy() {
        let (root, cat, parent) = catalog("root");
        let entries: Vec<(String, String, Option<String>)> =
            ["Old", "New"].iter().map(|n| (format!("{parent}/{n}"), n.to_string(), None)).collect();
        let v = dated_by_exif(&cat, lib::collections_from_registry(&entries));
        let names: Vec<&str> = v.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["New", "Old"], "newest shoot first, though Old was copied last");
        assert!(v[0].start.starts_with("2023-11") && v[1].start.starts_with("2020-09"), "{} {}", v[0].start, v[1].start);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn child_tiles_carry_the_shoot_dates_the_order_and_the_orientation() {
        let (root, cat, parent) = catalog("child");
        let st = crate::privacy::PrivacyState::default();
        let cards = child_cards(&cat, &st, &parent).unwrap();
        let names: Vec<&str> = cards.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["New", "Old"], "sorted by the shoot date");
        assert!(cards[0].start.starts_with("2023-11"), "{}", cards[0].start);
        assert_eq!(cards[0].portrait, Some(true), "the stored dimensions say portrait");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #61: a collection with plain folders between it and its parent is the parent's child (it was hidden from the root, because a
    /// collection is above it, and not listed under the parent either); one with another COLLECTION between belongs to that one.
    #[test]
    fn a_collection_below_plain_folders_is_the_parents_child_and_one_below_a_collection_is_that_ones() {
        let (root, cat, parent) = catalog("nested");
        let st = crate::privacy::PrivacyState::default();
        cat.collection_add(&parent, "Parent", "registered").unwrap();
        let mk = |rel: &str, name: &str| {
            let dir = format!("{parent}/{rel}");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::File::create(format!("{dir}/b.cr3")).unwrap();
            cat.collection_add(&dir, name, "registered").unwrap();
            dir
        };
        mk("2026/Day 3/Deep", "Deep"); // 2026 and Day 3 are folders, not collections
        let inside_old = mk("Old/inner/Grand", "Grand"); // Old is a collection
        let names = |of: &str| child_cards(&cat, &st, of).unwrap().into_iter().map(|c| c.name).collect::<Vec<_>>();
        let mut under_parent = names(&parent);
        under_parent.sort();
        assert_eq!(under_parent, ["Deep", "New", "Old"], "Deep is the parent's child through the plain folders; Grand is not");
        assert_eq!(names(&format!("{parent}/Old")), ["Grand"], "Grand belongs to Old, the collection nearest above it");
        assert!(names(&inside_old).is_empty());
        // the helper: the nearest of several, never itself, and a folder's prefix is not enough ("Old" is not above "Older/x")
        let all: Vec<String> = ["e:/a", "e:/a/b", "e:/a/bc"].iter().map(|s| s.to_string()).collect();
        assert_eq!(nearest_collection_above(&all, "e:/a/b/c/d"), Some("e:/a/b"));
        assert_eq!(nearest_collection_above(&all, "e:/a/bc/x"), Some("e:/a/bc"));
        assert_eq!(nearest_collection_above(&all, "e:/a/b"), Some("e:/a"));
        assert_eq!(nearest_collection_above(&all, "e:/a"), None);
        assert_eq!(nearest_collection_above(&all, "e:/z/y"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1128: the library folder, and any folder listed in Settings, is never a parent: what is directly under it is at the Library's top
    /// level, and its own loose photos are one more collection beside them. (A first start with Pictures as the library drew one card,
    /// Pictures, with every other folder inside it.)
    #[test]
    fn a_listed_folder_is_never_a_parent_so_its_folders_are_the_top_level() {
        let base = std::env::temp_dir().join(format!("sl-listed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let photo = |dir: &std::path::Path, name: &str| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(name), b"raw").unwrap();
        };
        let (pictures, second, bare) = (base.join("Pictures"), base.join("Second"), base.join("Bare"));
        photo(&pictures, "loose.cr3");
        photo(&pictures.join("FastFoto"), "a.cr3");
        photo(&pictures.join("Old Photos"), "b.cr3");
        photo(&pictures.join("Old Photos/Scans"), "c.cr3");
        photo(&second, "loose.cr3");
        photo(&second.join("Trip"), "d.cr3");
        photo(&bare.join("Zoo"), "e.cr3"); // a listed folder with no loose photos
        let key = |p: &std::path::Path| ing::pathkey::canon(&p.to_string_lossy());
        let (cat, _) = storylight_catalog::Catalog::open_at(&base.join("c.slcat"), None).unwrap();
        let listed = |p: &std::path::Path| ing::MediaResource { path: key(p), ..Default::default() };
        let settings = ing::Settings { folders: Some(vec![listed(&pictures), listed(&second), listed(&bare)]), ..Default::default() }.normalized();
        cat.save_settings(&settings).unwrap();
        for root in [&pictures, &second, &bare] {
            cat.walk_register(root, true, true, &|| false).unwrap();
        }
        let mut top: Vec<String> = top_entries(&cat, "library").unwrap().into_iter().map(|(_, n, _)| n).collect();
        top.sort();
        assert_eq!(top, ["FastFoto", "Old Photos", "Pictures", "Second", "Trip", "Zoo"], "every folder directly under a listed one, and the listed ones with loose photos");
        let st = crate::privacy::PrivacyState::default();
        let inside = |p: &std::path::Path| child_cards(&cat, &st, &key(p)).unwrap().into_iter().map(|c| c.name).collect::<Vec<_>>();
        assert!(inside(&pictures).is_empty(), "nothing nests under Pictures: {:?}", inside(&pictures));
        assert!(inside(&second).is_empty(), "nor under the second listed folder");
        assert_eq!(inside(&pictures.join("Old Photos")), ["Scans"], "a deeper folder still nests under its own parent");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1171 (JW's screenshot): a listed folder whose own photos are gone showed a card at "0 photos", dated by its folders' photos.
    #[test]
    fn a_listed_folders_card_is_its_loose_photos_alone() {
        let base = std::env::temp_dir().join(format!("sl-listed-card-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let pictures = base.join("Pictures");
        std::fs::create_dir_all(pictures.join("Trip")).unwrap();
        for f in ["loose.cr3", "Trip/a.cr3"] {
            std::fs::write(pictures.join(f), b"raw").unwrap();
        }
        let key = |p: &std::path::Path| ing::pathkey::canon(&p.to_string_lossy());
        let (cat, _) = storylight_catalog::Catalog::open_at(&base.join("c.slcat"), None).unwrap();
        let listed = ing::MediaResource { path: key(&pictures), ..Default::default() };
        cat.save_settings(&ing::Settings { folders: Some(vec![listed]), ..Default::default() }.normalized()).unwrap();
        cat.walk_register(&pictures, true, true, &|| false).unwrap();
        let at = |f: &str, t: i64| storylight_catalog::LoadedImage { path: key(&pictures.join(f)), captured_at: Some(t) };
        let (old, new) = (1_000_000_000, 1_700_000_000);
        cat.load_images(&[at("loose.cr3", new), at("Trip/a.cr3", old)]).unwrap();
        let card = |cat: &storylight_catalog::Catalog| top_described(cat, "library").unwrap().into_iter().find(|c| c.name == "Pictures");
        let shown = card(&cat).expect("a card while it has loose photos");
        assert_eq!((shown.count, shown.start, shown.end), (1, fmt_local(new), fmt_local(new)), "its own photo's date, not the older one inside Trip");
        std::fs::remove_file(pictures.join("loose.cr3")).unwrap();
        assert!(card(&cat).is_none(), "no loose photos, no card");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1128: the rule is "the topmost folders that hold photos, never counting the listed folder", not one level deep. With the import template's
    /// year folders (Pictures/2026/Some event): a year holding no photos is no collection, so "Some event" is at the top level; a year holding photos
    /// of its own ("2025") is at the top level, and its event is inside it.
    #[test]
    fn below_a_listed_folder_the_topmost_folders_with_photos_are_the_top_level() {
        let base = std::env::temp_dir().join(format!("sl-listed-years-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let pictures = base.join("Pictures");
        for dir in ["", "2026/Some event", "2025", "2025/Other event"] {
            std::fs::create_dir_all(pictures.join(dir)).unwrap();
            std::fs::write(pictures.join(dir).join("a.cr3"), b"raw").unwrap();
        }
        let key = |p: &std::path::Path| ing::pathkey::canon(&p.to_string_lossy());
        let (cat, _) = storylight_catalog::Catalog::open_at(&base.join("c.slcat"), None).unwrap();
        let listed = ing::MediaResource { path: key(&pictures), ..Default::default() };
        cat.save_settings(&ing::Settings { folders: Some(vec![listed]), ..Default::default() }.normalized()).unwrap();
        cat.walk_register(&pictures, true, true, &|| false).unwrap();
        let mut top: Vec<String> = top_entries(&cat, "library").unwrap().into_iter().map(|(_, n, _)| n).collect();
        top.sort();
        assert_eq!(top, ["2025", "Pictures", "Some event"]);
        let st = crate::privacy::PrivacyState::default();
        let inside: Vec<String> = child_cards(&cat, &st, &key(&pictures.join("2025"))).unwrap().into_iter().map(|c| c.name).collect();
        assert_eq!(inside, ["Other event"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1128: un-nesting never un-hides. A listed folder that is Sensitive, Archived or Locked keeps that state on every collection under it: none of
    /// them is in the Library, Welcome leaves them out, and a locked one is still locked by the listed folder's password.
    #[test]
    fn what_comes_out_of_a_hidden_listed_folder_stays_hidden() {
        for kind in ["sensitive", "archived", "locked"] {
            let base = std::env::temp_dir().join(format!("sl-listed-{kind}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let top_folder = base.join("Listed");
            for dir in [top_folder.clone(), top_folder.join("One"), top_folder.join("One/Deeper"), top_folder.join("Two")] {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("a.cr3"), b"raw").unwrap();
            }
            let key = |p: &std::path::Path| ing::pathkey::canon(&p.to_string_lossy());
            let (cat, _) = storylight_catalog::Catalog::open_at(&base.join("c.slcat"), None).unwrap();
            let listed = ing::MediaResource { path: key(&top_folder), ..Default::default() };
            cat.save_settings(&ing::Settings { folders: Some(vec![listed]), ..Default::default() }.normalized()).unwrap();
            cat.walk_register(&top_folder, true, true, &|| false).unwrap();
            match kind {
                "sensitive" => cat.set_collection_privacy(&key(&top_folder), false, true).unwrap(),
                "archived" => cat.set_collection_privacy(&key(&top_folder), true, false).unwrap(),
                _ => cat.set_collection_lock(&key(&top_folder), Some("hash")).unwrap(),
            }
            let all = cat.collection_privacy_all().unwrap();
            let hidden = crate::privacy::hidden_from_home(&all);
            let names = |set: &str| {
                let mut v: Vec<String> = top_entries(&cat, set).unwrap().into_iter().map(|(_, n, _)| n).collect();
                v.sort();
                v
            };
            for under in ["One", "One/Deeper", "Two"] {
                let p = key(&top_folder.join(under));
                let mine = &all[&p];
                assert!(match kind { "sensitive" => mine.sensitive, "archived" => mine.archived, _ => mine.locked && mine.lock_owner.is_some() }, "{kind}: {under} inherits it");
                assert!(crate::privacy::is_hidden(&p, &hidden), "{kind}: {under} is left out of Welcome");
            }
            if kind == "locked" {
                assert_eq!(names("library"), ["Listed"], "a locked folder stays one closed card: what is in it, names and number, takes the password");
                // opened, what is in it shows as before: inside its card
                let st = crate::privacy::PrivacyState::default();
                st.unlock(&key(&top_folder), 10, std::time::Instant::now());
                let mut inside: Vec<(String, bool)> = child_cards(&cat, &st, &key(&top_folder)).unwrap().into_iter().map(|c| (c.name, c.closed)).collect();
                inside.sort();
                assert_eq!(inside, [("One".to_string(), false), ("Two".to_string(), false)]);
            } else {
                assert!(names("library").is_empty(), "{kind}: nothing of it is in the Library: {:?}", names("library"));
                assert_eq!(names(kind), ["Listed", "One", "Two"], "{kind}: they are the set's top level");
            }
            let _ = std::fs::remove_dir_all(&base);
        }
    }

    /// #707: a Locked child that is not open is a name and nothing else (no frames, no count, no dates); open, it is described as any other.
    #[test]
    fn a_locked_child_tile_shows_its_name_and_nothing_of_what_is_inside_until_it_is_open() {
        let (root, cat, parent) = catalog("childlock");
        let st = crate::privacy::PrivacyState::default();
        let old = format!("{parent}/Old");
        cat.set_collection_lock(&old, Some(&ing::password::hash_with("pw", 1000).unwrap())).unwrap();
        let shut = child_cards(&cat, &st, &parent).unwrap();
        let tile = shut.iter().find(|c| c.name == "Old").unwrap();
        assert!(tile.locked && tile.closed && tile.sample.is_empty() && tile.stacks.is_empty() && tile.count == 0 && tile.start.is_empty() && tile.portrait.is_none(), "{:?}", (tile.count, &tile.start));
        let other = shut.iter().find(|c| c.name == "New").unwrap();
        assert!(!other.locked && other.count > 0, "an unlocked sibling is described as usual");
        st.unlock(&old, 10, std::time::Instant::now());
        let open = child_cards(&cat, &st, &parent).unwrap();
        let tile = open.iter().find(|c| c.name == "Old").unwrap();
        assert!(tile.locked && !tile.closed && tile.count > 0 && !tile.start.is_empty(), "open for its window: described, and still marked locked");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod walk_tests {
    use super::*;

    /// #324: Add collection registers the folder and every photo-holding folder under it as nested collections
    /// ("walk"), also a folder outside the library root.
    #[test]
    fn add_collection_registers_the_folder_and_the_photo_folders_below_it() {
        let root = std::env::temp_dir().join(format!("sl-add-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let parent = root.join("Trips");
        for (dir, file) in [("Safari", "s.cr3"), ("Safari/Birds", "b.cr3"), ("_exports", "x.jpg")] {
            std::fs::create_dir_all(parent.join(dir)).unwrap();
            std::fs::write(parent.join(dir).join(file), b"raw").unwrap();
        }
        let cat = std::sync::Arc::new(storylight_catalog::Catalog::open_at(&root.join("t.slcat"), None).unwrap().0);
        // what the Add-collection row does: register the folder itself (the user's own add), then walk below it
        let parent_s = parent.to_string_lossy().into_owned();
        cat.collection_add(&parent_s, &ing::pathkey::display_name(&parent_s), "registered").unwrap();
        start_walk(cat.clone(), parent_s);
        let rows = || {
            let walked = cat.walked_collections().unwrap();
            let mut v: Vec<(String, bool)> = cat.collections().unwrap().into_iter().map(|c| (c.1, walked.contains(&c.0))).collect();
            v.sort();
            v
        };
        // Until the rows are what is expected, not until there are three: the walk adds a collection and marks it walked in two statements,
        // and the last row can be read between them.
        let expected = vec![("Birds".to_string(), true), ("Safari".to_string(), true), ("Trips".to_string(), false)];
        let start = std::time::Instant::now();
        while rows() != expected && start.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(
            rows(),
            expected,
            "the folder itself is the user's own add; the folders below it are walked; _exports is skipped"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod stack_name_tests {
    use super::*;
    use storylight_catalog::{Catalog, ExifRow, NewDraftStack};

    /// #309: a stack's name belongs to the stack, not to its first photo. A name stored under a photo's key (the
    /// `names` table, keyed `folder|first file`) must not turn up on that photo once it is a loose photo, nor
    /// replace the name of a stack that photo is now in.
    #[test]
    fn a_name_follows_its_stack_not_the_photo_it_was_first_stored_under() {
        let root = std::env::temp_dir().join(format!("sl-stack-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (cat, _) = Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let dir = root.join("shoot").to_string_lossy().replace('\\', "/");
        cat.collection_add(&dir, "shoot", "registered").unwrap();
        let rows: Vec<ExifRow> = ["a.cr3", "b.cr3", "c.cr3", "d.cr3"]
            .iter()
            .map(|f| ExifRow { path: format!("{dir}/{f}"), model: None, exif_json: None, captured_at: Some(1000), width: None, height: None })
            .collect();
        cat.set_exif_rows(&rows).unwrap();
        // "Sunset" was given when a.cr3 led the stack; a.cr3 has since been dragged out, and b+c stay as the stack "Sunset"
        cat.set_name(SCOPE, &lib::grouping_key(&dir, "a.cr3"), Some("Sunset")).unwrap();
        // another stack, d alone is loose; and a stack named "Dunes" whose first photo, a.cr3, was once named "Sunset"
        cat.replace_draft_stacks(&dir, &[NewDraftStack { name: Some("Sunset".into()), files: vec!["b.cr3".into(), "c.cr3".into()] }]).unwrap();

        let out = open_stacks(&cat, &dir).unwrap();
        let by_first = |f: &str| out.iter().find(|g| g.frames.first().is_some_and(|x| x.filename.eq_ignore_ascii_case(f))).unwrap_or_else(|| panic!("no grouping starts at {f}: {:?}", out.iter().map(|g| (&g.key, &g.name)).collect::<Vec<_>>()));
        assert_eq!(by_first("a.cr3").name, None, "a loose photo is not named by a stale name stored under its file");
        assert_eq!(by_first("b.cr3").name.as_deref(), Some("Sunset"), "the stack keeps its own name");
        assert_eq!(by_first("d.cr3").name, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn shoot(tag: &str) -> (std::path::PathBuf, Catalog, String) {
        let root = std::env::temp_dir().join(format!("sl-loose-name-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (cat, _) = Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let dir = root.join("shoot").to_string_lossy().replace('\\', "/");
        cat.collection_add(&dir, "shoot", "registered").unwrap();
        let rows: Vec<ExifRow> = ["a.cr3", "b.cr3", "c.cr3", "d.cr3"]
            .iter()
            .map(|f| ExifRow { path: format!("{dir}/{f}"), model: None, exif_json: None, captured_at: Some(1000), width: None, height: None })
            .collect();
        cat.set_exif_rows(&rows).unwrap();
        // c and d are a stack (a folder shows nothing before it has been grouped); a and b are loose
        cat.replace_draft_stacks(&dir, &[NewDraftStack { name: None, files: vec!["c.cr3".into(), "d.cr3".into()] }]).unwrap();
        (root, cat, dir)
    }

    fn shown_name(cat: &Catalog, dir: &str, file: &str) -> Option<String> {
        let out = open_stacks(cat, dir).unwrap();
        out.iter().find(|g| g.frames.iter().any(|x| x.filename.eq_ignore_ascii_case(file))).unwrap().name.clone()
    }

    fn undo(cat: &Catalog, redo: bool) {
        crate::commands::history::step(cat, crate::commands::history::LIBRARY, redo, storylight_catalog::Actor::User).unwrap();
    }

    /// #1162 (JW 12-24): a single photo's name is still there on the next read and after a restart, and undoes.
    #[test]
    fn a_loose_photos_name_stays() {
        let (root, cat, dir) = shoot("stays");
        let key = lib::grouping_key(&dir, "a.cr3");
        let rename = |cat: &Catalog, id: &str, n: Option<&str>| crate::commands::name::rename(cat, id, &key, n, storylight_catalog::Actor::User).unwrap();
        assert!(rename(&cat, "n1", Some("Monarch")));
        assert_eq!(shown_name(&cat, &dir, "a.cr3").as_deref(), Some("Monarch"));
        assert_eq!(shown_name(&cat, &dir, "b.cr3"), None);
        drop(cat);
        let (cat, _) = Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        assert_eq!(shown_name(&cat, &dir, "a.cr3").as_deref(), Some("Monarch"), "after a restart");
        undo(&cat, false);
        assert_eq!(shown_name(&cat, &dir, "a.cr3"), None, "undone");
        undo(&cat, true);
        assert_eq!(shown_name(&cat, &dir, "a.cr3").as_deref(), Some("Monarch"), "redone");
        assert!(rename(&cat, "n2", None), "cleared");
        assert_eq!(shown_name(&cat, &dir, "a.cr3"), None);
        undo(&cat, false);
        assert_eq!(shown_name(&cat, &dir, "a.cr3").as_deref(), Some("Monarch"), "the clear undone");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The row an older build wrote for a loose photo (plain `folder|file` key, no stack in the history).
    fn old_loose_name(cat: &Catalog, key: &str, name: &str) {
        use storylight_catalog::{ops::By, Actor, Op, SeqId};
        crate::commands::record_change(cat, crate::commands::name::TOPIC, "old", crate::commands::history::LIBRARY, Actor::User, |tx| {
            let forward = Op::SetName { scope: SCOPE.into(), key: key.into(), name: Some(name.into()), stack: None };
            let inverse = forward.apply(tx, &By { actor: Actor::User, seq: SeqId::next() })?;
            Ok(((), Some(crate::commands::Recorded { forward, inverse, label: format!("Rename to {name}") })))
        })
        .unwrap();
    }

    /// #1162: names already typed for single photos come back, and can be changed, cleared and undone. A row the history does
    /// not show as a loose photo's is left alone (#309).
    #[test]
    fn names_already_typed_for_loose_photos_come_back() {
        let (root, cat, dir) = shoot("old");
        let (a, b) = (lib::grouping_key(&dir, "a.cr3"), lib::grouping_key(&dir, "b.cr3"));
        old_loose_name(&cat, &a, "Monarch");
        cat.set_name(SCOPE, &b, Some("Nobody knows whose")).unwrap();
        assert_eq!(shown_name(&cat, &dir, "a.cr3").as_deref(), Some("Monarch"));
        assert_eq!(shown_name(&cat, &dir, "b.cr3"), None);
        let rename = |id: &str, n: Option<&str>| crate::commands::name::rename(&cat, id, &a, n, storylight_catalog::Actor::User).unwrap();
        rename("n1", Some("Goldenrod"));
        assert_eq!(shown_name(&cat, &dir, "a.cr3").as_deref(), Some("Goldenrod"));
        rename("n2", None);
        assert_eq!(shown_name(&cat, &dir, "a.cr3"), None, "cleared: the old name does not come back");
        undo(&cat, false);
        undo(&cat, false);
        assert_eq!(shown_name(&cat, &dir, "a.cr3").as_deref(), Some("Monarch"), "back to the old name");
        undo(&cat, false);
        assert_eq!(shown_name(&cat, &dir, "a.cr3"), None, "the old rename still undoes");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #309 with #1162: a name given to a stack stays with the stack; its first photo, taken out, is unnamed.
    #[test]
    fn a_stacks_name_given_by_command_does_not_land_on_a_photo_that_leaves_it() {
        let (root, cat, dir) = shoot("leaves");
        cat.replace_draft_stacks(&dir, &[NewDraftStack { name: None, files: vec!["a.cr3".into(), "b.cr3".into()] }]).unwrap();
        let key = lib::grouping_key(&dir, "a.cr3");
        crate::commands::name::rename(&cat, "n1", &key, Some("Sunset"), storylight_catalog::Actor::User).unwrap();
        cat.replace_draft_stacks(&dir, &[NewDraftStack { name: Some("Sunset".into()), files: vec!["b.cr3".into(), "c.cr3".into()] }]).unwrap();
        assert_eq!(shown_name(&cat, &dir, "a.cr3"), None);
        assert_eq!(shown_name(&cat, &dir, "b.cr3").as_deref(), Some("Sunset"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
pub(crate) mod brackets_tests {
    use super::*;
    use storylight_catalog::{Catalog, ExifRow};

    /// A catalog in a scratch folder (named after the test plus the process id,
    /// CONTRIBUTING 7) with `frames` stored as `(name, shutter, captured_at)` at f/8, ISO 100.
    pub(crate) fn catalog_with(name: &str, frames: &[(&str, &str, i64)]) -> (std::path::PathBuf, Catalog, String) {
        let root = std::env::temp_dir().join(format!("sl-brackets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (cat, _) = Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let dir = root.join("shoot").to_string_lossy().replace('\\', "/");
        let rows: Vec<ExifRow> = frames
            .iter()
            .map(|(file, shutter, at)| {
                let facts = ing::capture::ExifFacts {
                    shutter: Some((*shutter).into()),
                    aperture: Some(8.0),
                    iso: Some(100),
                    captured_at: Some(*at),
                    ..Default::default()
                };
                ExifRow {
                    path: format!("{dir}/{file}"),
                    model: None,
                    exif_json: Some(serde_json::to_string(&facts).unwrap()),
                    captured_at: Some(*at),
                    width: None,
                    height: None,
                }
            })
            .collect();
        cat.set_exif_rows(&rows).unwrap();
        (root, cat, dir)
    }

    /// #1113 (JW: "it's 2"): three raws of a bracket and the camera's JPG are two photos wherever a folder is counted.
    #[test]
    fn a_bracket_and_its_jpg_are_two_photos_in_every_folder_count() {
        let (root, cat, dir) = catalog_with("units", &[("A.CR3", "1/125", 1000), ("B.CR3", "1/500", 1000), ("C.CR3", "1/30", 1001), ("D.JPG", "1/125", 1001)]);
        let units = units_of(&cat, &dir).unwrap();
        assert_eq!(units.len(), 3, "the raws, not the camera's JPG: {units:?}");
        assert_eq!(folded_in(&cat, &dir), 2);
        let all: Vec<String> = ["a.cr3", "b.cr3", "c.cr3", "d.jpg"].iter().map(|f| ing::pathkey::canon(&format!("{dir}/{f}"))).collect();
        assert_eq!(photos_among(&units, &all), 2);
        assert_eq!(crate::reach::describe_from_catalog(&cat, &dir, "Shoot", None, crate::reach::State::Offline).count, 2, "an offline tile");
        // and Claude's tools: collection_list's frames column, frame_list's card counts, sheet_list's per-stack count
        cat.collection_add(&dir, "Shoot", "registered").unwrap();
        cat.replace_draft_stacks(&dir, &[storylight_catalog::NewDraftStack { name: None, files: ["a.cr3", "b.cr3", "c.cr3", "d.jpg"].map(String::from).to_vec() }]).unwrap();
        let tags = brackets_of(&cat, &dir).unwrap();
        assert!(tags.values().filter(|t| !t.unit.is_empty()).all(|t| units.values().any(|u| *u == t.unit)), "the page's tags name the same unit: {tags:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1113 slice 5: what the units cost over a large library (500 folders of 100). `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn time_the_units_over_a_large_library() {
        let root = std::env::temp_dir().join(format!("sl-units-time-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (cat, _) = Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let dirs: Vec<String> = (0..500).map(|d| format!("c:/units-time/f{d:03}")).collect();
        let mut rows = Vec::new();
        for dir in &dirs {
            for i in 0..100usize {
                let facts = ing::capture::ExifFacts { shutter: Some(["1/125", "1/500", "1/30"][i % 3].into()), aperture: Some(8.0), iso: Some(100), captured_at: Some(1000 + (i / 3) as i64 * 10), ..Default::default() };
                rows.push(ExifRow { path: format!("{dir}/f{i:05}.cr3"), model: Some("Canon EOS R5".into()), exif_json: Some(serde_json::to_string(&facts).unwrap()), captured_at: facts.captured_at, width: Some(8192), height: Some(5464) });
            }
        }
        cat.set_exif_rows(&rows).unwrap();
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let folded: usize = dirs.iter().map(|d| folded_in(&cat, d)).sum();
            println!("units of 500 folders, 50,000 photos: {:?}, {folded} folded", t.elapsed());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1113: a count reads the folder's own rows, and only files that are still there fold.
    #[test]
    fn a_unit_count_takes_only_what_is_in_the_folder() {
        let (root, cat, dir) = catalog_with("units-own", &[("A.CR3", "1/125", 1000), ("B.CR3", "1/500", 1000), ("C.CR3", "1/30", 1001), ("sub/D.CR3", "1/125", 1000)]);
        assert_eq!(cat.exif_under(&dir).unwrap().len(), 3, "not the nested folder's row");
        let units = units_stored(&cat, &dir).unwrap();
        let entry = |f: &str| lib::MediaEntry { path: std::path::PathBuf::from(format!("{dir}/{f}")), mtime: None, size: 0 };
        assert_eq!(folded_among(&units, &[entry("a.cr3"), entry("b.cr3"), entry("c.cr3")]), 2);
        assert_eq!(folded_among(&units, &[entry("a.cr3")]), 0, "two rows whose files are gone take nothing off");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn brackets_are_found_from_the_stored_exif() {
        let (root, cat, dir) = catalog_with("found", &[("A.CR3", "1/125", 1000), ("B.CR3", "1/500", 1001), ("C.CR3", "1/30", 1002)]);
        let tags = brackets_of(&cat, &dir).expect("brackets");
        assert_eq!(tags.len(), 3, "{tags:?}");
        assert_eq!(tags.values().filter(|t| t.role == lib::brackets::Role::Base).count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A shutter of 1/0 made an infinite exposure that panicked bracket detection, so
    /// the command failed and that collection silently had no brackets (#527). The
    /// frame is now one without exposure data: no bracket, and no error.
    #[test]
    fn a_frame_with_an_impossible_shutter_gives_no_bracket_and_no_error() {
        let (root, cat, dir) = catalog_with("nan", &[("A.CR3", "1/125", 1000), ("B.CR3", "1/0", 1001), ("C.CR3", "1/30", 1002)]);
        let tags = brackets_of(&cat, &dir).expect("an impossible shutter is not an error");
        assert!(tags.is_empty(), "{tags:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod home_versions_tests {
    use super::*;

    /// #245: Welcome's data carries each tile photo's mtime. A photo whose file changed has a new version (so the page gives its tile a
    /// new thumbnail address), and one that did not keeps its version.
    #[test]
    fn home_carries_each_tile_photos_mtime_and_a_changed_file_gets_a_new_one() {
        let root = std::env::temp_dir().join(format!("sl-home-versions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("Shoot");
        std::fs::create_dir_all(&dir).unwrap();
        let at = |secs: u64| std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        for (name, secs) in [("a.jpg", 1_700_000_000u64), ("b.jpg", 1_700_000_100), ("c.jpg", 1_700_000_200)] {
            let f = std::fs::File::create(dir.join(name)).unwrap();
            f.set_modified(at(secs)).unwrap();
        }
        let (cat, _) = storylight_catalog::Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let dir_s = dir.to_string_lossy().replace('\\', "/");
        cat.collection_add(&dir_s, "Shoot", "registered").unwrap();
        cat.record_recent("collection", &dir_s, 20).unwrap();
        let state = CatalogState(std::sync::Arc::new(cat));

        let before = home_data_now(&state, 1);
        let key = |n: &str| ing::pathkey::canon(&format!("{dir_s}/{n}"));
        assert!(!before.recent_collections.is_empty(), "the collection is on Welcome");
        for (n, secs) in [("a.jpg", 1_700_000_000i64), ("b.jpg", 1_700_000_100), ("c.jpg", 1_700_000_200)] {
            assert_eq!(before.versions.get(&key(n)), Some(&secs), "{n}: its mtime travels with the tile data: {:?}", before.versions);
        }
        // a.jpg is edited elsewhere: its mtime moves; b and c do not
        std::fs::File::options().write(true).open(dir.join("a.jpg")).unwrap().set_modified(at(1_700_009_999)).unwrap();
        let after = home_data_now(&state, 1);
        assert_eq!(after.versions.get(&key("a.jpg")), Some(&1_700_009_999), "a changed photo has a new version");
        assert_eq!(after.versions.get(&key("b.jpg")), before.versions.get(&key("b.jpg")), "an unchanged one keeps its version");
        assert_eq!(after.versions.get(&key("c.jpg")), before.versions.get(&key("c.jpg")));
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// The cost of opening the Library, step by step, on a COPY of a real catalog (the survey's B3): set `STORYLIGHT_TIMING_CATALOG=<copy.slcat>` and run this test
/// with `--ignored --nocapture`. Reads the catalog copy and lists the registered folders; writes nothing of JW's.
#[cfg(test)]
mod library_open_timing {
    use super::*;

    #[test]
    #[ignore = "measures on a copy of a real catalog: STORYLIGHT_TIMING_CATALOG=<copy.slcat>"]
    fn library_open_timing() {
        let Ok(copy) = std::env::var("STORYLIGHT_TIMING_CATALOG") else {
            eprintln!("set STORYLIGHT_TIMING_CATALOG to a copy of a catalog; nothing to run");
            return;
        };
        if !std::path::Path::new(&copy).exists() {
            return;
        }
        // never the live catalog: only a copy under another name (JW's is `catalog.slcat`, which also gets migrated and written when opened)
        assert!(
            !copy.replace('\\', "/").to_ascii_lowercase().ends_with("/catalog.slcat") && !copy.to_ascii_lowercase().contains("appdata"),
            "point STORYLIGHT_TIMING_CATALOG at a COPY (not catalog.slcat, not under AppData): {copy}"
        );
        let (cat, _) = storylight_catalog::Catalog::open_at(std::path::Path::new(&copy), None).unwrap();
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
        for round in 1..=3 {
            let t = std::time::Instant::now();
            let rows = cat.collections().unwrap();
            let paths: Vec<String> = rows.iter().map(|(p, ..)| ing::pathkey::canon(p)).collect();
            let all = cat.collection_privacy_all().unwrap();
            let privs: Vec<_> = paths.iter().map(|p| all.get(p).cloned().unwrap_or_default()).collect();
            let top = crate::privacy::top_of_set("library", &paths, &privs, &crate::privacy::listed_folders(&cat.settings(), &all));
            let entries: Vec<(String, String, Option<String>)> = rows.iter().enumerate().filter(|(i, _)| top[*i]).map(|(_, (path, name, _s, cover))| (path.clone(), name.clone(), cover.clone())).collect();
            let a = ms(t);
            let t2 = std::time::Instant::now();
            let reach = crate::reach::Reach::new(&cat);
            let b0 = ms(t2);
            let t3 = std::time::Instant::now();
            let described = crate::reach::collections_described(&cat, &entries);
            let b = ms(t3);
            let t4 = std::time::Instant::now();
            let dated = dated_by_exif(&cat, described);
            let c = ms(t4);
            let _ = reach;
            println!(
                "round {round}: {} collections registered, {} at the top; catalog reads {a:.1} ms, Reach::new {b0:.1} ms, describe each (folder listings) {b:.1} ms, exif dates {c:.1} ms; total {:.1} ms ({} tiles)",
                rows.len(),
                entries.len(),
                a + b0 + b + c,
                dated.len()
            );
        }
    }
}

#[cfg(test)]
mod home_mix_tests {
    use super::*;

    const DAY: i64 = 24 * 3600;

    /// A catalog of `n` collections, one shot every 45 days back from `newest`, each with `files` jpgs and a stack of its first two; the
    /// catalog, the root folder and the paths of the collections (newest first).
    fn world(tag: &str, n: usize, files: usize) -> (CatalogState, std::path::PathBuf, Vec<String>) {
        let root = std::env::temp_dir().join(format!("sl-home-mix-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&root.join("t.slcat"), None).unwrap();
        let newest = 1_800_000_000i64;
        let mut dirs = Vec::new();
        for c in 0..n {
            let dir = root.join(format!("shoot{c:02}"));
            std::fs::create_dir_all(&dir).unwrap();
            let dir_s = dir.to_string_lossy().replace('\\', "/");
            cat.collection_add(&dir_s, &format!("Shoot {c:02}"), "registered").unwrap();
            let shot = newest - c as i64 * 45 * DAY;
            let mut images = Vec::new();
            for f in 0..files {
                std::fs::File::create(dir.join(format!("p{f:02}.jpg"))).unwrap();
                images.push(storylight_catalog::LoadedImage { path: format!("{dir_s}/p{f:02}.jpg"), captured_at: Some(shot - f as i64) });
            }
            cat.load_images(&images).unwrap();
            if files >= 2 {
                cat.stack_create(&dir_s, &["p00.jpg".to_string(), "p01.jpg".to_string()], None).unwrap();
            }
            dirs.push(dir_s);
        }
        (CatalogState(std::sync::Arc::new(cat)), root, dirs)
    }

    /// Every tile of the answer as (collection, tier): the collection tiles, the stack tiles, the photos.
    fn tiles(d: &HomeData) -> Vec<(String, &'static str)> {
        let c = d.recent_collections.iter().map(|c| (ing::pathkey::canon(&c.path), c.tier));
        let s = d.random_stacks.iter().map(|s| (ing::pathkey::canon(&s.collection), s.tier));
        let p = d.recent_photos.iter().map(|p| (ing::pathkey::canon(&p.collection), p.tier));
        c.chain(s).chain(p).collect()
    }

    /// What a window of 10 collection tiles, 6 stack tiles and 16 photos shows: the front of each list.
    fn window(d: &HomeData) -> Vec<(String, &'static str)> {
        let c = d.recent_collections.iter().take(10).map(|c| (ing::pathkey::canon(&c.path), c.tier));
        let s = d.random_stacks.iter().take(6).map(|s| (ing::pathkey::canon(&s.collection), s.tier));
        let p = d.recent_photos.iter().take(16).map(|p| (ing::pathkey::canon(&p.collection), p.tier));
        c.chain(s).chain(p).collect()
    }

    /// #1113: a stack that is one bracket is one photo, so Welcome draws no stack tile for it (the page drops a tile that says 1).
    #[test]
    fn a_stack_that_is_one_bracket_is_not_a_welcome_stack() {
        let (cat, _root, dirs) = world("one-bracket", 1, 4);
        let bracket = ["r0.cr3", "r1.cr3", "r2.cr3"];
        for f in bracket {
            std::fs::File::create(std::path::Path::new(&dirs[0]).join(f)).unwrap();
        }
        let rows: Vec<storylight_catalog::ExifRow> = [("r0.cr3", "1/125"), ("r1.cr3", "1/500"), ("r2.cr3", "1/30")]
            .iter()
            .map(|(f, shutter)| {
                let facts = ing::capture::ExifFacts { shutter: Some((*shutter).into()), aperture: Some(8.0), iso: Some(100), captured_at: Some(1000), ..Default::default() };
                storylight_catalog::ExifRow { path: ing::pathkey::canon(&format!("{}/{f}", dirs[0])), model: None, exif_json: Some(serde_json::to_string(&facts).unwrap()), captured_at: Some(1000), width: None, height: None }
            })
            .collect();
        cat.0.set_exif_rows(&rows).unwrap();
        assert_eq!(units_stored(&cat.0, &dirs[0]).unwrap().len(), 3, "the three raws are one unit");
        cat.0.stack_create(&dirs[0], &bracket.map(String::from), None).unwrap();
        let d = home_data_now(&cat, 3);
        let counts: Vec<usize> = d.random_stacks.iter().map(|s| s.count).collect();
        assert_eq!(counts, [2], "the stack of two jpgs is drawn, the bracket's is not: {counts:?}");
    }

    /// #1059 step 1: the plan says where its time went: every part has a name and a count in the one line, and the counts are the work done.
    #[test]
    fn the_plan_reports_where_its_time_went() {
        let (cat, _root, dirs) = world("timed", 12, 12);
        let (d, t) = home_data_timed(&cat, 5);
        let line = t.line(&d);
        for part in ["catalog reads", "collections pass", "stacks pass", "photos pass", "reserve picks", "folder listings", "filler lists", "file checks", "plan:"] {
            assert!(line.contains(part), "the line names {part}: {line}");
        }
        assert!(!line.contains("folder checks"), "no folder is checked up front (#1059): {line}");
        assert!((t.listings_n.get() as usize) <= dirs.len(), "a folder is listed at most once, and only when it comes up: {line}");
        assert!(t.listings_n.get() > 0 && t.fillers_n.get() > 0 && t.checks_n.get() > 0, "the work was counted: {line}");
        assert!(t.total_ms.get() >= t.collections_ms.get() && t.total_ms.get() > 0.0, "the whole is at least a part: {line}");
        assert!(line.contains(&format!("{} collections", d.recent_collections.len())), "{line}");
    }

    #[test]
    fn forty_collections_over_five_years_give_the_mix_and_one_opened_a_hundred_times_is_not_favoured() {
        let (cat, root, dirs) = world("forty", 40, 12);
        // the oldest collection is the one he lives in: opened 100 times, its photos too
        let old = dirs.last().unwrap();
        for k in 0..100 {
            cat.0.record_recent("collection", old, 20).unwrap();
            cat.0.record_recent("photo", &format!("{old}/p{:02}.jpg", k % 12), 60).unwrap();
        }
        let d = home_data_now(&cat, 21);
        let w = window(&d);
        assert!(w.len() >= 30, "the window is full: {}", w.len());
        let share = |t: &str| w.iter().filter(|(_, x)| *x == t).count() as f32 / w.len() as f32;
        assert!((share("recent") - 0.5).abs() < 0.1, "recent {:?}", w);
        assert!((share("less_recent") - 0.25).abs() < 0.1, "less recent {}", share("less_recent"));
        assert!((share("older") - 0.25).abs() < 0.1, "older {}", share("older"));
        let mut per = std::collections::HashMap::new();
        for (c, _) in tiles(&d) {
            *per.entry(c).or_insert(0) += 1;
        }
        assert!(per.values().all(|&n| n <= 2), "no collection more than twice: {per:?}");
        assert!(per.get(&ing::pathkey::canon(old)).copied().unwrap_or(0) <= 2, "the one opened 100 times has no more than two");
        // the tier counts the answer reports are the tiles' own
        let total = d.mix.recent + d.mix.less_recent + d.mix.older;
        assert_eq!(total, tiles(&d).len());
        assert_eq!(d.mix.collections, 40);
        // no tile has a neighbour from the same collection, in any of the three lists
        for list in [d.recent_collections.iter().map(|c| ing::pathkey::canon(&c.path)).collect::<Vec<_>>(), d.random_stacks.iter().map(|s| ing::pathkey::canon(&s.collection)).collect(), d.recent_photos.iter().map(|p| ing::pathkey::canon(&p.collection)).collect()] {
            assert!(list.windows(2).all(|w| w[0] != w[1]), "{list:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1059 step 2: Welcome checks no folder up front. A catalog of 1000 collections, 988 of them on folders that do not exist, still gives the full plan
    /// from the 12 that do, never shows a missing one, reads only the few folders it considers, and its reply carries the counts and the undecodable list.
    #[test]
    fn a_thousand_collections_most_on_missing_folders_give_a_full_plan_without_checking_each_folder_and_carry_counts_and_undecodable() {
        let (cat, root, dirs) = world("thousand", 12, 6);
        let mut missing = Vec::new();
        for c in 0..988 {
            let dir_s = format!("{}/gone/never{c:03}", root.to_string_lossy().replace('\\', "/"));
            cat.0.collection_add(&dir_s, &format!("Never {c:03}"), "registered").unwrap();
            // the catalog still knows 3 photos of it (and a recent date: a missing folder with a new date is the case that would be picked first)
            let imgs: Vec<storylight_catalog::LoadedImage> =
                (0..3).map(|f| storylight_catalog::LoadedImage { path: format!("{dir_s}/p{f}.jpg"), captured_at: Some(1_800_000_000 - c as i64) }).collect();
            cat.0.load_images(&imgs).unwrap();
            missing.push(dir_s);
        }
        cat.0.set_decode_error(&format!("{}/p03.jpg", dirs[0]), "bad header").unwrap();
        let (d, times) = home_data_timed(&cat, 5);
        eprintln!("#1059 synthetic 1000 collections: {}", times.line(&d));
        assert_eq!(d.recent_collections.len(), HOME_COLLECTIONS.min(12), "the plan is full from the existing ones");
        assert!(d.recent_collections.iter().all(|c| !c.path.contains("/gone/")), "a missing folder is skipped, never shown");
        assert!(d.recent_photos.iter().all(|p| !p.path.contains("/gone/")));
        // (the 988 missing folders all carry the newest dates, so the mixer tries them first; each costs one failed listing, never a folder check up front)
        // the counts: every collection, once; a missing one by the catalog's own count, a drawn one by its folder's listing
        assert_eq!(d.counts.len(), 1000);
        let count_of = |p: &str| d.counts.iter().find(|(k, _)| *k == ing::pathkey::canon(p)).map(|(_, n)| *n);
        assert_eq!(count_of(&missing[0]), Some(3), "a collection that is not drawn: the catalog's count");
        assert_eq!(count_of(&dirs[0]), Some(6));
        // the undecodable list is the catalog's own
        assert_eq!(d.undecodable, cat.0.decode_errors_all().unwrap());
        assert_eq!(d.undecodable.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A drawn collection's count is its folder's listing, not the catalog's short count (a folder not fully imported yet).
    #[test]
    fn a_drawn_collection_is_counted_by_its_folder_not_by_the_catalog() {
        let (cat, root, dirs) = world("exact", 3, 6);
        for f in 0..4 {
            std::fs::File::create(std::path::Path::new(&dirs[0]).join(format!("extra{f}.jpg"))).unwrap(); // on disk, no catalog row
        }
        let d = home_data_now(&cat, 9);
        let n = d.counts.iter().find(|(k, _)| *k == ing::pathkey::canon(&dirs[0])).map(|(_, n)| *n);
        assert_eq!(n, Some(10), "the folder holds 10; the catalog knows 6");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn three_collections_fill_with_no_blanks() {
        let (cat, root, _) = world("three", 3, 12);
        let d = home_data_now(&cat, 3);
        assert_eq!(d.recent_collections.len(), 3, "each has its tile");
        assert_eq!(d.random_stacks.len(), 3, "each has its stack (no stack is drawn twice)");
        assert_eq!(d.recent_photos.len(), 3 * 12, "every photo of the three, once: the cap is raised, the slots not left empty");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_same_visit_draws_the_same_tiles_and_a_new_visit_a_different_older_tier() {
        let (cat, root, _) = world("visit", 40, 6);
        let key = |d: &HomeData| -> Vec<String> { d.recent_photos.iter().map(|p| p.path.clone()).collect() };
        let a = home_data_now(&cat, 100);
        let b = home_data_now(&cat, 100);
        assert_eq!(key(&a), key(&b));
        assert_eq!(a.recent_collections.iter().map(|c| c.path.clone()).collect::<Vec<_>>(), b.recent_collections.iter().map(|c| c.path.clone()).collect::<Vec<_>>());
        let older = |d: &HomeData| -> Vec<String> { let mut v: Vec<String> = tiles(d).into_iter().filter(|(_, t)| *t == "older").map(|(c, _)| c).collect(); v.sort(); v };
        let c = home_data_now(&cat, 101);
        assert_ne!(older(&a), older(&c), "another visit, other old shoots");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sensitive_archived_and_locked_collections_are_absent_and_rejects_are_never_shown() {
        let (cat, root, dirs) = world("hidden", 12, 8);
        cat.0.set_collection_privacy(&dirs[0], false, true).unwrap(); // the newest is Sensitive
        cat.0.set_collection_privacy(&dirs[1], true, false).unwrap(); // the next Archived
        // reject every photo of a third but one
        for f in 1..8 {
            cat.0.set_flag(&storylight_ingest::location::File::parse(&format!("{}/p{f:02}.jpg", dirs[2])).unwrap(), -1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
        }
        for seed in 0..6 {
            let d = home_data_now(&cat, seed);
            let all = tiles(&d);
            assert!(all.iter().all(|(c, _)| *c != ing::pathkey::canon(&dirs[0]) && *c != ing::pathkey::canon(&dirs[1])), "seed {seed}: a hidden collection is on Welcome");
            assert!(d.recent_photos.iter().all(|p| !p.path.ends_with("p01.jpg") || !p.path.contains("shoot02")), "a reject is on Welcome");
            for f in 2..8 {
                assert!(d.recent_photos.iter().all(|p| !p.path.contains("shoot02") || !p.path.ends_with(&format!("p{f:02}.jpg"))), "seed {seed}: p{f:02} of shoot02 is a reject");
            }
            // the picks come first inside a collection: a pick is drawn before any other photo of its shoot
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1041: the reserve holds up to 3 of each kind after the plan's own, none of them in the plan, none from an Archived, Sensitive or Locked collection, and
    /// the plan itself is what it was without a reserve (the first 10, 10 and 48 are unchanged).
    #[test]
    fn the_reserve_is_three_more_of_each_kind_never_hidden_and_never_in_the_plan() {
        let (cat, root, dirs) = world("reserve", 30, 12);
        cat.0.set_collection_privacy(&dirs[0], false, true).unwrap(); // Sensitive
        cat.0.set_collection_privacy(&dirs[1], true, false).unwrap(); // Archived
        let hidden = [ing::pathkey::canon(&dirs[0]), ing::pathkey::canon(&dirs[1])];
        for seed in 0..5 {
            let d = home_data_now(&cat, seed);
            assert_eq!(d.recent_collections.len(), HOME_COLLECTIONS, "seed {seed}: the plan keeps its 10");
            assert_eq!(d.reserve.collections.len(), HOME_RESERVE, "seed {seed}: three collections in reserve");
            assert_eq!(d.reserve.photos.len(), HOME_RESERVE, "seed {seed}: three photos in reserve");
            assert!(d.random_stacks.len() <= HOME_STACKS && d.reserve.stacks.len() <= HOME_RESERVE);
            let plan: std::collections::HashSet<String> = d.recent_collections.iter().map(|c| ing::pathkey::canon(&c.path)).collect();
            assert!(d.reserve.collections.iter().all(|c| !plan.contains(&ing::pathkey::canon(&c.path))), "seed {seed}: a reserve collection is already a tile");
            let plan_photos: std::collections::HashSet<String> = d.recent_photos.iter().map(|p| ing::pathkey::canon(&p.path)).collect();
            assert!(d.reserve.photos.iter().all(|p| !plan_photos.contains(&ing::pathkey::canon(&p.path))), "seed {seed}: a reserve photo is already a tile");
            for c in &d.reserve.collections {
                assert!(!hidden.contains(&ing::pathkey::canon(&c.path)), "seed {seed}: a hidden collection is in the reserve");
            }
            for p in &d.reserve.photos {
                assert!(!hidden.contains(&ing::pathkey::canon(&p.collection)) && !hidden.iter().any(|h| ing::pathkey::canon(&p.path).starts_with(h.as_str())), "seed {seed}: a photo of a hidden collection is in the reserve");
            }
            for s in &d.reserve.stacks {
                assert!(!hidden.contains(&ing::pathkey::canon(&s.collection)), "seed {seed}: a stack of a hidden collection is in the reserve");
            }
            // each reserve photo and strip is covered by a version, as every drawn photo is
            for p in &d.reserve.photos {
                assert!(d.versions.contains_key(&ing::pathkey::canon(&p.path)), "a reserve photo has its version");
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_small_catalog_has_no_reserve_and_loses_nothing() {
        let (cat, root, _) = world("noreserve", 3, 12);
        let d = home_data_now(&cat, 3);
        assert_eq!((d.reserve.collections.len(), d.reserve.stacks.len(), d.reserve.photos.len()), (0, 0, 0), "everything is already drawn: nothing is left over");
        assert_eq!((d.recent_collections.len(), d.random_stacks.len(), d.recent_photos.len()), (3, 3, 36));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_collections_picks_come_before_its_other_photos() {
        let (cat, root, dirs) = world("picks", 1, 10);
        cat.0.set_flag(&storylight_ingest::location::File::parse(&format!("{}/p07.jpg", dirs[0])).unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
        for seed in 0..5 {
            let d = home_data_now(&cat, seed);
            assert!(d.recent_photos[0].path.ends_with("p07.jpg"), "seed {seed}: {:?}", d.recent_photos.first().map(|p| &p.path));
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod home_gone_tests {
    use super::home_gone_of;
    use std::collections::HashSet;

    fn set(v: &[&str]) -> HashSet<String> {
        v.iter().map(|s| storylight_ingest::pathkey::canon(s)).collect()
    }

    /// #1012: what Welcome's plan draws is named gone when its collection is out of the catalog or not a folder, when its photo's file is missing, and
    /// when its collection has become Archived, Sensitive or Locked (so it leaves at once); everything else is left alone.
    #[test]
    fn welcome_names_what_is_gone_and_a_hidden_collection_leaves_at_once() {
        let known = set(&["E:/h/a", "E:/h/b", "E:/h/secret", "E:/h/nodir"]);
        let hidden = set(&["E:/h/secret"]);
        let exists = |p: &str| !p.ends_with("missing.cr3");
        let is_dir = |p: &str| !p.ends_with("nodir");
        let colls: Vec<String> = ["E:/h/a", "E:/h/b", "E:/h/removed", "E:/h/secret", "E:/h/nodir"].map(String::from).into();
        let photos: Vec<String> = ["E:/h/a/1.cr3", "E:/h/a/missing.cr3", "E:/h/secret/2.cr3"].map(String::from).into();
        let gone = home_gone_of(&known, &hidden, &exists, &is_dir, &colls, &photos);
        assert_eq!(gone, ["E:/h/removed", "E:/h/secret", "E:/h/nodir", "E:/h/a/missing.cr3", "E:/h/secret/2.cr3"], "the removed one, the hidden one and its photo, the folder that is no folder, the missing file");
        assert!(home_gone_of(&known, &hidden, &exists, &is_dir, &colls[..2], &photos[..1]).is_empty(), "nothing gone: nothing named");
        let spelled = home_gone_of(&known, &hidden, &exists, &is_dir, &["e:\\H\\SECRET".to_string()], &[]);
        assert_eq!(spelled.len(), 1, "a collection is the same collection spelled another way");
    }
}

#[cfg(test)]
mod one_word_search_tests {
    /// #1196: a second phrase, or the palette closing, ends the first job.
    #[test]
    fn a_newer_search_stops_the_older_one() {
        let slot = std::sync::Mutex::new(None);
        let first = super::newest_search(&slot);
        assert!(!first.is_set());
        let second = super::newest_search(&slot);
        assert!(first.is_set() && !second.is_set());
        let closing = super::newest_search(&slot);
        assert!(second.is_set() && !closing.is_set());
    }
}

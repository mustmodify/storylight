//! Keeps `photos.tags` current (#697): the tags line the full-text index searches and `photo_search` reads.
//!
//! No tag is stored as such; they are derived on read ([`storylight_library::tags::FrameTags`]) from the EXIF and stats in the
//! catalog, the analysis record on disk, and the user's hand corrections. This turns them into one line of words per photo,
//! written to the catalog (where a trigger puts it in the index) at the moments the inputs change:
//!
//! - a collection's camera-info pass ends ([`refresh_under`], called by `library_cmds::exif_ranked`);
//! - a collection's measuring pass ends (`quality/ranked` with `done`: the stats, sharpness and people and objects passes);
//! - the user corrects a tag (`photo.tag.changed`);
//! - at startup, for every collection with a measured photo and no line yet (the first run after the schema change).
//!
//! Only a changed line is written.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use storylight_bus::{Filter, Subscription};
use storylight_catalog::Catalog;
use storylight_library::tags::FrameTags;

fn line_of(path: &str, exif: Option<&str>, stats: Option<&str>, edits: std::collections::BTreeMap<String, storylight_catalog::TagEdit>) -> String {
    let corrections = crate::library_cmds::corrections_from(edits);
    FrameTags::stored(path, exif, stats, &corrections).all().join(" ")
}

/// Recompute the tags line of every measured photo under `dir` (the whole catalog when blank). Returns how many changed.
pub fn refresh_under(cat: &Catalog, dir: &str) -> usize {
    let rows = match cat.analysis_under(dir) {
        Ok(r) => r,
        Err(e) => {
            crate::applog::warn("proc", &format!("tag index: reading {dir} failed: {e}"));
            return 0;
        }
    };
    let edits = cat.tag_edits_under(dir).unwrap_or_default();
    let lines: Vec<(String, String)> = rows
        .into_iter()
        .map(|(p, exif, stats)| {
            let mine = edits.get(&storylight_ingest::pathkey::canon(&p)).cloned().unwrap_or_default();
            let line = line_of(&p, exif.as_deref(), stats.as_deref(), mine);
            (p, line)
        })
        .collect();
    cat.set_photo_tags(&lines).unwrap_or_else(|e| {
        crate::applog::warn("proc", &format!("tag index: writing {dir} failed: {e}"));
        0
    })
}

/// Recompute one photo's line (after a hand correction).
pub fn refresh_photo(cat: &Catalog, path: &str) {
    let key = storylight_ingest::pathkey::canon(path);
    let place = storylight_ingest::location::File::parse(&key).ok(); // text that is no place is no photo row
    let (exif, stats) = place.as_ref().and_then(|f| cat.photo_record(f).ok().flatten()).map(|r| (r.exif_json, r.stats_json)).unwrap_or_default();
    let edits = place.as_ref().and_then(|f| cat.tag_edits_of(f).ok()).unwrap_or_default();
    let line = line_of(&key, exif.as_deref(), stats.as_deref(), edits);
    let _ = cat.set_photo_tags(&[(key, line)]);
}

/// Collections being refreshed now, so a burst of events for one runs once.
static BUSY: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static SUBSCRIPTIONS: OnceLock<Vec<Subscription>> = OnceLock::new();

fn refresh_collection_later(cat: Arc<Catalog>, collection: String) {
    {
        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        if !busy.get_or_insert_with(HashSet::new).insert(collection.clone()) {
            return;
        }
    }
    let _ = crate::spawn::spawn_named("tag-rewrite", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Normal, move || {
        refresh_under(&cat, &collection);
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).remove(&collection);
    });
}

/// Write every line again in the background (the tag words were edited, #790): one chore over the collections that have measured photos.
pub fn refresh_all_later(cat: Arc<Catalog>) {
    let todo = cat.collection_paths_with_facts().unwrap_or_default();
    if todo.is_empty() {
        return;
    }
    let spec = crate::tasks::Spec {
        kind: "tags",
        label: "Indexing tags for search".into(),
        resource: crate::tasks::Resource::Io,
        class: crate::tasks::Class::Chore,
        total: todo.len(),
        writes_disk: true,
    };
    crate::tasks::spawn_job_task(spec, move |task| {
        let mut changed = 0;
        for (i, dir) in todo.iter().enumerate() {
            crate::tasks::throttle_for_item(crate::tasks::Resource::Io, task, true); // a chore: waits while JW's own work is using the disk
            changed += refresh_under(&cat, dir);
            crate::tasks::progress(task, i + 1);
        }
        Ok(format!("{changed} photos"))
    });
}

/// Follow the events that change tags, and fill in the lines of collections that have none (startup).
pub fn init(cat: Arc<Catalog>) {
    let for_ranked = cat.clone();
    let ranked = storylight_bus::bus().subscribe(Filter::exact("quality/ranked"), move |m| {
        if m.payload.get("done").and_then(|v| v.as_bool()) == Some(true) {
            if let Some(c) = m.payload.get("collection").and_then(|v| v.as_str()) {
                refresh_collection_later(for_ranked.clone(), c.to_string());
            }
        }
    });
    let for_edit = cat.clone();
    let edited = storylight_bus::bus().subscribe(Filter::exact(crate::commands::tag::CHANGED), move |m| {
        if let Some(p) = m.payload.get("path").and_then(|v| v.as_str()) {
            let (cat, p) = (for_edit.clone(), p.to_string());
            let _ = crate::spawn::spawn_named("tag-rewrite-photo", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Normal, move || refresh_photo(&cat, &p));
        }
    });
    let _ = SUBSCRIPTIONS.set(vec![ranked, edited]);

    // The rules changed since the lines were written (#530): every line is rewritten from the stored records, collection by collection.
    let rules = storylight_library::tags::TAG_RULES;
    let stale = cat.tag_rules_stale(rules).unwrap_or(false);
    let mut todo = if stale { cat.collection_paths_with_facts().unwrap_or_default() } else { cat.collections_with_untagged().unwrap_or_default() };
    todo.dedup();
    if todo.is_empty() {
        if stale {
            let _ = cat.tag_rules_done(rules);
        }
        return;
    }
    let spec = crate::tasks::Spec {
        kind: "tags",
        label: "Indexing tags for search".into(),
        resource: crate::tasks::Resource::Io,
        class: crate::tasks::Class::Chore,
        total: todo.len(),
        writes_disk: true,
    };
    crate::tasks::spawn_job_task(spec, move |task| {
        let mut changed = 0;
        for (i, dir) in todo.iter().enumerate() {
            crate::tasks::throttle_for_item(crate::tasks::Resource::Io, task, true); // a chore: waits while JW's own work is using the disk
            changed += refresh_under(&cat, dir);
            crate::tasks::progress(task, i + 1);
        }
        if stale {
            let _ = cat.tag_rules_done(rules);
        }
        Ok(format!("{changed} photos"))
    });
}

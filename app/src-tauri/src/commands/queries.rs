//! The questions the page asks the catalog or a file (#988 sha 2): each is a row of the table with its effects stated, and the Tauri handler
//! the page already calls is a thin door onto the same function, so the page's calls do not change (they stay direct calls, not the bus).
//!
//! * `photo.caption.get { path }` -> `{ caption }`: the Info card's caption field (#529).
//! * `photo.tags.list { paths }` -> `{ tags: { path: [tag] } }`: what the palette's search matches besides filenames (#691).
//! * `photo.path.shown.get { paths }` -> `{ shown: { path: text } }`: each path as the platform writes it (what "Copy file path" puts on the clipboard, #1070 A3).
//! * `tag.vocabulary.list` -> `{ words }`: the words the Tags card's "+" chip suggests.
//! * `crop.hints.get { paths }` -> `{ hints: { path: CropHints } }`: where the eyes, faces and heads are, from detections already stored (#758).
//! * `develop.edit.get { path }` -> `{ edit }`: a photo's stored edit alone (#251). An unreadable row is an error, not "no edit" (#341).
//! * `photo.shot.get { path }` -> `{ rows: [[label, value]] }`: how the shot was taken, from the raw's header.
//! * `camera.profiles.list { model }` -> `{ profiles }`: every colour profile for a camera.
//!
//! None is offered to agents (`mcp: None`): the agent door has its own tools for the same things (`develop_get`, `command_list`), settled
//! with the MCP group of #988.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{json, Value};
use storylight_catalog::Catalog;

use super::{Ctx, Run};

fn text<'a>(c: &'a Ctx, key: &str) -> Result<&'a str, String> {
    c.msg.payload.get(key).and_then(Value::as_str).ok_or_else(|| format!("{key} is required"))
}

fn texts(c: &Ctx, key: &str) -> Vec<String> {
    c.msg.payload.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// A photo's caption, or none.
pub fn caption_of(cat: &Catalog, path: &str) -> Result<Option<String>, String> {
    let Ok(file) = storylight_ingest::location::File::parse(path) else { return Ok(None) }; // text that is no place has no caption
    cat.transaction(|tx| tx.caption_of(&file)).map_err(|e| e.to_string())
}

pub fn caption_get(c: &Ctx) -> Result<Run, String> {
    Ok(Run::Done(json!({ "caption": caption_of(c.cat, text(c, "path")?)? })))
}

/// The tags (hand corrections included) of some photos, by canonical path; photos with no tag are left out.
pub fn tags_of(cat: &Catalog, paths: &[String]) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for p in paths {
        let (exif, stats) = storylight_ingest::location::File::parse(p).ok().and_then(|f| cat.photo_record(&f).ok().flatten()).map(|r| (r.exif_json, r.stats_json)).unwrap_or_default();
        let corrections = crate::library_cmds::tag_corrections_of(cat, p);
        let tags = storylight_library::tags::FrameTags::stored(p, exif.as_deref(), stats.as_deref(), &corrections).all();
        if !tags.is_empty() {
            out.insert(storylight_catalog::pathkey::canon(p), tags);
        }
    }
    out
}

pub fn tags_list(c: &Ctx) -> Result<Run, String> {
    Ok(Run::Done(json!({ "tags": tags_of(c.cat, &texts(c, "paths")) })))
}

/// A path as the platform writes it: a file or a folder read by the location module; text that is no place comes back as it was.
pub fn shown_of(text: &str) -> String {
    use storylight_ingest::location::{File, Folder};
    if let Ok(f) = File::parse(text) {
        return f.to_string();
    }
    Folder::parse(text).map(|f| f.to_string()).unwrap_or_else(|_| text.to_string())
}

pub fn path_shown_get(c: &Ctx) -> Result<Run, String> {
    Ok(Run::Done(json!({ "shown": texts(c, "paths").into_iter().map(|p| { let s = shown_of(&p); (p, s) }).collect::<HashMap<_, _>>() })))
}

/// The Settings > Import example folder: where an event named "Spring Concert", shot 2026-08-08, would go under `root` with `template`, as the platform writes it (the same
/// `destination_for` the import uses).
pub fn template_example(template: &str, root: &str) -> String {
    let root = if root.trim().is_empty() { "<library>" } else { root.trim() };
    let s = storylight_ingest::Settings { folder_template: template.to_string(), import_destination: root.to_string(), ..Default::default() };
    shown_of(&storylight_ingest::destination_for(&s, "Spring Concert", "2026-08-29 12:00:00").to_string_lossy())
}

pub fn template_preview_get(c: &Ctx) -> Result<Run, String> {
    let (t, r) = (text(c, "template").unwrap_or_default(), text(c, "root").unwrap_or_default());
    Ok(Run::Done(json!({ "example": template_example(&t, &r) })))
}

pub fn vocabulary_list(_: &Ctx) -> Result<Run, String> {
    Ok(Run::Done(json!({ "words": storylight_library::tags::vocabulary() })))
}

/// Where the eyes, faces and heads are in some photos, by canonical path; photos with nothing stored are left out.
pub fn hints_of(paths: Vec<String>) -> HashMap<String, storylight_library::CropHints> {
    paths.into_iter().filter_map(|p| storylight_library::crop_hints(&p).map(|h| (storylight_catalog::pathkey::canon(&p), h))).collect()
}

pub fn crop_hints_get(c: &Ctx) -> Result<Run, String> {
    Ok(Run::Done(json!({ "hints": hints_of(texts(c, "paths")) })))
}

pub fn edit_get(c: &Ctx) -> Result<Run, String> {
    let edit = crate::stored_edit(c.cat, text(c, "path")?)?;
    Ok(Run::Done(json!({ "edit": edit })))
}

/// How the shot was taken, as (label, value) rows; empty for a non-raw or an unreadable file.
pub fn shot_rows(path: &str) -> Vec<(String, String)> {
    storylight_ingest::capture::read_shot_info(&PathBuf::from(path)).unwrap_or_default()
}

pub fn shot_get(c: &Ctx) -> Result<Run, String> {
    Ok(Run::Done(json!({ "rows": shot_rows(text(c, "path")?) })))
}

/// What is outstanding for a photo (the gold dot's hover card, #1032): see [`crate::work::pending_for`].
pub fn pending_list(c: &Ctx) -> Result<Run, String> {
    Ok(Run::Done(crate::work::pending_for(text(c, "path")?)))
}

/// Every colour profile for a camera model (waits for the DCP index when the startup scan has not finished).
pub fn profiles_of(model: &str) -> Vec<String> {
    storylight_pipeline::profile_names(storylight_pipeline::dcp::for_camera(model))
}

pub fn profiles_list(c: &Ctx) -> Result<Run, String> {
    Ok(Run::Done(json!({ "profiles": profiles_of(text(c, "model")?) })))
}

/// `photo.export.clashes.get { dir, paths }` -> `{ clashes }`: how many of the export's names are already taken in the folder (the Export screen says so
/// before it starts). Reads the folder; 0 for one that is not there yet.
pub fn export_clashes_get(c: &Ctx) -> Result<Run, String> {
    let paths = texts(c, "paths");
    Ok(Run::Done(json!({ "clashes": crate::export::name_clashes(std::path::Path::new(text(c, "dir")?.trim()), &paths) })))
}

/// `photo.export.items.get { lists: { name: [paths] } }` -> `{ lists: { name: { paths, unmerged, line } } }`: each of the Export screen's lists as the
/// photos it writes (#1156): a bracket is one, our merge of it or else its middle exposure, and `line` says so for the unmerged ones. Reads the catalog
/// and looks for each merge's file.
pub fn export_items_get(c: &Ctx) -> Result<Run, String> {
    let lists = c.msg.payload.get("lists").and_then(Value::as_object).ok_or("lists is required")?;
    let mut out = serde_json::Map::new();
    for (name, paths) in lists {
        let paths: Vec<String> = paths.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let folded = crate::export_items::fold(c.cat, &paths, crate::export_items::Asked::Photos);
        out.insert(name.clone(), json!({ "line": crate::export_items::unmerged_line(folded.unmerged), "paths": folded.paths, "unmerged": folded.unmerged }));
    }
    Ok(Run::Done(json!({ "lists": out })))
}

/// `develop.wb.eyedropper.get { path, x, y }` -> `{ temp, tint }`: the Temp and Tint that make the spot neutral. Reads only (the page sets the two sliders as
/// one gesture of its own); `develop.wb.eyedropper.run` is the same computation that also stores them, for the agent.
pub fn wb_eyedropper_get(c: &Ctx) -> Result<Run, String> {
    let coord = |k: &str| c.msg.payload.get(k).and_then(Value::as_f64).map(|v| v as f32).ok_or(format!("{k} is required (0 to 1, a fraction of the frame)"));
    let (temp, tint) = super::develop::wb_eyedropper(c.cat, text(c, "path")?, coord("x")?, coord("y")?)?;
    Ok(Run::Done(json!({ "temp": temp, "tint": tint })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::find;

    /// Ask the table's row `id`, as the bus would: its `run` over a payload.
    fn ask(cat: &Catalog, id: &str, payload: Value) -> Result<Value, String> {
        let spec = find(id).unwrap_or_else(|| panic!("{id} is a row of the table"));
        let msg = storylight_bus::Message::backend(id, payload);
        match (spec.run)(&Ctx { cat, msg: &msg, bus: storylight_bus::bus() })? {
            Run::Done(v) => Ok(v),
            Run::Ops(_) | Run::OpsInto(..) => panic!("{id} is a question: it changes nothing"),
        }
    }

    /// #1048 step 4a: the page asks every one of these through the bus now (its Tauri twins are gone), and each runs on its own thread, not the command lane:
    /// they read the disk, the catalog or the GPU, and a read never waits behind a write.
    /// #1070 A3: "Copy file path" asks the backend how the platform writes each path; a file or a folder, either separator; text that is no place stays.
    #[test]
    fn a_path_is_shown_the_platforms_way() {
        let want = |p: &str| storylight_ingest::location::File::parse(p).unwrap().to_string();
        assert_eq!(shown_of("D:/Shoots/A/IMG_1.CR3"), want("D:\\Shoots\\A\\IMG_1.CR3"), "either separator reads the same place");
        assert_eq!(shown_of("D:/Shoots/A/"), storylight_ingest::location::Folder::parse("D:/Shoots/A").unwrap().to_string(), "a folder");
        assert_eq!(shown_of("not a place"), "not a place");
        assert!(!shown_of("D:/Shoots/A/IMG_1.CR3").contains('/') || !cfg!(windows), "on Windows the shown form uses backslashes");
    }

    /// #1070 A3: the Settings > Import example comes from the import's own destination rule: every placeholder filled, no empty segment.
    #[test]
    fn the_import_example_is_the_destination_the_import_uses() {
        let want = storylight_ingest::location::Folder::parse("E:/Lib/2026/2026-08 Spring Concert/29").unwrap().to_string();
        assert_eq!(template_example("{yyyy}/{yyyy}-{mm} {name}//{dd}", "E:/Lib"), want);
    }

    #[test]
    fn the_page_reads_are_rows_off_the_lane() {
        for id in [
            "photo.caption.get", "photo.tags.list", "photo.path.shown.get", "import.template.example.get", "tag.vocabulary.list", "crop.hints.get", "develop.edit.get", "photo.shot.get", "camera.profiles.list",
            "photo.export.clashes.get", "photo.export.items.get", "develop.wb.eyedropper.get",
        ] {
            let spec = find(id).unwrap_or_else(|| panic!("{id} is a row"));
            assert!(spec.effects.writes.is_empty() && spec.mcp.is_none(), "{id} only reads and is the page's");
            assert!(crate::commands::list::OFF_LANE.contains(&id), "{id} runs off the command lane");
        }
        let d = std::env::temp_dir().join(format!("sl-queries4a-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.jpg"), b"x").unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let n = |paths: Value| ask(&cat, "photo.export.clashes.get", json!({ "dir": d.to_string_lossy(), "paths": paths })).unwrap()["clashes"].clone();
        assert_eq!(n(json!(["c:/x/a.cr3", "c:/x/b.cr3"])), 1, "a.jpg is taken, b.jpg is not");
        assert_eq!(n(json!(["c:/x/b.cr3", "c:/y/b.cr3"])), 1, "two photos with one name: the second is -2 inside the export");
        assert!(ask(&cat, "develop.wb.eyedropper.get", json!({ "path": "c:/x/a.cr3", "x": 2.0, "y": 0.5 })).unwrap_err().contains("0 to 1"), "a spot off the frame is refused by the same function");
        assert_eq!(ask(&cat, "develop.wb.eyedropper.get", json!({ "path": "c:/x/a.cr3", "x": 0.5 })).unwrap_err(), "y is required (0 to 1, a fraction of the frame)");
    }

    #[test]
    fn the_questions_are_rows_and_answer_what_the_handlers_answer() {
        let d = std::env::temp_dir().join(format!("sl-queries-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let path = "c:/queries988/heron.cr3";
        cat.load_images(&[storylight_catalog::LoadedImage { path: path.into(), captured_at: None }]).unwrap();
        cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(path).unwrap(), Some("A heron at dawn"))).unwrap();
        cat.develop_set(path, r#"{"exposure":0.5}"#).unwrap();
        cat.develop_set("c:/queries988/bad.cr3", "{not json").unwrap();

        assert_eq!(ask(&cat, "photo.caption.get", json!({ "path": path })).unwrap()["caption"], "A heron at dawn");
        assert!(ask(&cat, "photo.caption.get", json!({ "path": "c:/queries988/none.cr3" })).unwrap()["caption"].is_null(), "no caption is null");
        assert_eq!(ask(&cat, "photo.caption.get", json!({})).unwrap_err(), "path is required");

        assert_eq!(ask(&cat, "develop.edit.get", json!({ "path": path })).unwrap()["edit"]["exposure"], 0.5);
        assert!(ask(&cat, "develop.edit.get", json!({ "path": "c:/queries988/none.cr3" })).unwrap()["edit"].is_null(), "no row, no edit");
        assert!(ask(&cat, "develop.edit.get", json!({ "path": "c:/queries988/bad.cr3" })).unwrap()["edit"].is_null(), "a corrupt row reads as no edit");

        assert!(!ask(&cat, "tag.vocabulary.list", json!({})).unwrap()["words"].as_array().unwrap().is_empty());
        assert!(ask(&cat, "photo.tags.list", json!({ "paths": ["c:/queries988/none.cr3"] })).unwrap()["tags"].as_object().unwrap().is_empty(), "no tags: left out");
        assert!(ask(&cat, "crop.hints.get", json!({ "paths": ["c:/queries988/none.cr3"] })).unwrap()["hints"].as_object().unwrap().is_empty(), "nothing stored: left out");
        assert!(ask(&cat, "photo.shot.get", json!({ "path": "c:/queries988/none.cr3" })).unwrap()["rows"].as_array().unwrap().is_empty(), "an unreadable file has no rows");
        let _ = ask(&cat, "camera.profiles.list", json!({ "model": "no such camera" })).unwrap()["profiles"].as_array().expect("a list");
    }
}

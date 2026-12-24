//! Art filters as commands (#1144): list them, and put one on photos or take it off. The work is one field of each photo's edit
//! (`crate::art_filters`), so any number of photos is one step in the library history, with no decode.

use serde_json::{json, Value};

use super::{develop, Ctx, Run};

pub fn list(_: &Ctx) -> Result<Run, String> {
    let filters: Vec<Value> = crate::art_filters::ALL.iter().map(|f| json!({ "id": f.id, "name": f.name, "words": f.words })).collect();
    Ok(Run::Done(json!({ "filters": filters })))
}

/// Put the filter `id` on the photos at `strength` (0..100, default 100), or with no `id` take theirs off: the change
/// `develop.set` makes, one step for all of them.
pub fn run(c: &Ctx) -> Result<Run, String> {
    let p = &c.msg.payload;
    let paths = p.get("paths").cloned().ok_or("paths is required (a list of photo paths)")?;
    let filter = match p.get("id") {
        Some(Value::String(id)) => {
            if crate::art_filters::find(id).is_none() {
                let known: Vec<&str> = crate::art_filters::ALL.iter().map(|f| f.id).collect();
                return Err(format!("Not applied: there is no art filter \"{id}\". The filters are: {}.", known.join(", ")));
            }
            json!({ "id": id, "strength": p.get("strength").and_then(Value::as_f64).unwrap_or(100.0) })
        }
        Some(Value::Null) => Value::Null,
        _ => return Err("id is required: a filter's id (develop.artfilter.list), or null for no filter.".into()),
    };
    let mut payload = json!({ "paths": paths, "settings": { "art_filter": filter }, "mode": "set" });
    for key in ["actor", "seq"] {
        if let Some(v) = p.get(key) {
            payload[key] = v.clone();
        }
    }
    develop::many(&payload)
}

#[cfg(test)]
mod tests {
    use crate::commands::{execute, find};
    use serde_json::{json, Value};
    use storylight_catalog::Catalog;

    fn library(tag: &str) -> (std::path::PathBuf, Catalog, String) {
        let d = std::env::temp_dir().join(format!("sl-artfilter-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        std::fs::write(d.join("a.cr3"), b"raw").unwrap();
        let p = storylight_ingest::pathkey::canon(&d.join("a.cr3").to_string_lossy());
        cat.transaction(|tx| tx.set_exif(&p, None, None, None, None, None)).unwrap();
        (d, cat, p)
    }
    fn send(cat: &Catalog, command: &str, payload: Value) -> Result<Value, String> {
        execute(find(command).ok_or("no such command")?, cat, storylight_bus::bus(), &storylight_bus::Message::backend(command, payload))
    }
    fn stored(cat: &Catalog, p: &str) -> Value {
        serde_json::from_str(&cat.develop_get(p).unwrap().unwrap().0).unwrap()
    }
    fn last_label(cat: &Catalog) -> String {
        cat.history_list("library", 1).unwrap()[0].label.clone()
    }

    #[test]
    fn run_puts_a_filter_on_and_takes_it_off_and_leaves_the_sliders() {
        let (d, cat, p) = library("run");
        send(&cat, "develop.set", json!({ "paths": [p], "settings": { "exposure": 0.5 } })).unwrap();
        send(&cat, "develop.artfilter.run", json!({ "paths": [p], "id": "honey", "strength": 60 })).unwrap();
        assert_eq!(stored(&cat, &p)["art_filter"], json!({ "id": "honey", "strength": 60.0 }));
        assert_eq!((stored(&cat, &p)["exposure"].as_f64(), stored(&cat, &p)["temp"].as_f64().unwrap_or(0.0)), (Some(0.5), 0.0));
        assert_eq!(last_label(&cat), "Art filter Honey on 1 photo");
        send(&cat, "develop.artfilter.run", json!({ "paths": [p], "id": null })).unwrap();
        assert_eq!(stored(&cat, &p)["art_filter"], Value::Null);
        assert_eq!(last_label(&cat), "No art filter on 1 photo");
        send(&cat, "develop.artfilter.run", json!({ "paths": [p], "id": "noir" })).unwrap();
        assert_eq!(stored(&cat, &p)["art_filter"]["strength"], json!(100.0));
        let err = send(&cat, "develop.artfilter.run", json!({ "paths": [p], "id": "wibble" })).unwrap_err();
        assert!(err.contains("wibble"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_paste_carries_the_filter_and_a_photo_without_one_removes_it() {
        let (d, cat, a) = library("paste");
        std::fs::write(d.join("b.cr3"), b"raw").unwrap();
        let b = storylight_ingest::pathkey::canon(&d.join("b.cr3").to_string_lossy());
        cat.transaction(|tx| tx.set_exif(&b, None, None, None, None, None)).unwrap();
        send(&cat, "develop.artfilter.run", json!({ "paths": [a], "id": "icy" })).unwrap();
        send(&cat, "develop.set", json!({ "paths": [b], "from": a })).unwrap();
        assert_eq!(stored(&cat, &b)["art_filter"]["id"], json!("icy"));
        send(&cat, "develop.artfilter.run", json!({ "paths": [a], "id": null })).unwrap();
        send(&cat, "develop.set", json!({ "paths": [b], "from": a })).unwrap();
        assert_eq!(stored(&cat, &b)["art_filter"], Value::Null);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_vibe_carries_the_filter_at_the_strength_it_is_applied_with_and_replaces_the_photos() {
        let (d, cat, a) = library("vibe");
        std::fs::write(d.join("b.cr3"), b"raw").unwrap();
        let b = storylight_ingest::pathkey::canon(&d.join("b.cr3").to_string_lossy());
        cat.transaction(|tx| tx.set_exif(&b, None, None, None, None, None)).unwrap();
        let cat = std::sync::Arc::new(cat);
        let bus: &'static storylight_bus::Bus = Box::leak(Box::new(storylight_bus::Bus::new()));
        let _lane = crate::commands::init_on(bus, cat.clone());
        let call = |topic: &str, payload: Value| bus.call(storylight_bus::Message::backend(topic, payload), std::time::Duration::from_secs(20)).unwrap_or_else(|e| panic!("{topic}: {e}"));
        call("develop.artfilter.run", json!({ "paths": [a], "id": "sunset", "strength": 80 }));
        call("develop.vibe.set", json!({ "name": "with", "from": a, "groups": ["art_filter"] }));
        call("develop.vibe.run", json!({ "name": "with", "paths": [b], "strength": 50 }));
        assert_eq!(stored(&cat, &b)["art_filter"], json!({ "id": "sunset", "strength": 40.0 }));
        // a vibe with Light and no filter replaces the photo's filter; one without Light or Color leaves it
        call("develop.vibe.set", json!({ "name": "sharp", "from": a, "groups": ["detail"] }));
        call("develop.vibe.run", json!({ "name": "sharp", "paths": [b] }));
        assert_eq!(stored(&cat, &b)["art_filter"]["id"], json!("sunset"));
        call("develop.artfilter.run", json!({ "paths": [a], "id": null }));
        call("develop.set", json!({ "paths": [a], "settings": { "sharpen_amount": 20 } }));
        call("develop.vibe.set", json!({ "name": "plain", "settings": { "vignette_amount": -10, "art_filter": null }, "groups": ["effects", "art_filter"] }));
        call("develop.vibe.run", json!({ "name": "plain", "paths": [b] }));
        assert_eq!(stored(&cat, &b)["art_filter"]["id"], json!("sunset"), "no Light or Color: the filter stays");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_list_names_the_filters_in_the_screens_order() {
        let (d, cat, _) = library("list");
        let r = send(&cat, "develop.artfilter.list", json!({})).unwrap();
        let ids: Vec<&str> = r["filters"].as_array().unwrap().iter().map(|f| f["id"].as_str().unwrap()).collect();
        assert_eq!((ids.len(), ids[0], ids[22], ids[24]), (25, "clean", "smoky", "winter"));
        let _ = std::fs::remove_dir_all(&d);
    }
}

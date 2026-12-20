//! Lens corrections in the app (#604): the lensfun database read from the folder
//! the user chose (`lensfun_folder`; none of it is bundled), and the profile a
//! photo's lens gets from the camera facts the catalog already stores.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use storylight_catalog::Catalog;
use storylight_ingest::capture::ExifFacts;
use storylight_pipeline::lensfun::{LensDb, LensProfile};

use crate::applog;

/// The database read from one folder, kept until the setting names another one.
/// An unreadable or empty folder is not kept, so adding the files later takes
/// effect on the next open.
static DB: Mutex<Option<(String, Arc<LensDb>)>> = Mutex::new(None);

fn database(folder: &str) -> Option<Arc<LensDb>> {
    let folder = folder.trim();
    if folder.is_empty() {
        return None;
    }
    let mut kept = DB.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((f, db)) = kept.as_ref() {
        if f == folder {
            return Some(db.clone());
        }
    }
    let t = Instant::now();
    match LensDb::load_dir(Path::new(folder)) {
        Ok((db, skipped)) => {
            for s in &skipped {
                applog::warn("lens", &format!("lensfun file skipped: {s}"));
            }
            applog::perf(&format!("lensfun database ({} lenses)", db.lens_count()), t.elapsed().as_secs_f64() * 1000.0, 1500.0);
            if db.lens_count() == 0 {
                applog::warn("lens", &format!("no lensfun profiles in {folder}"));
                return None;
            }
            let db = Arc::new(db);
            *kept = Some((folder.to_string(), db.clone()));
            Some(db)
        }
        Err(e) => {
            applog::warn("lens", &format!("lensfun folder {folder} not read: {e:#}"));
            None
        }
    }
}

/// The correction for the photo at `path`, from its stored camera, lens, focal
/// length and aperture: None when no folder is set, the facts are not stored yet
/// (the background EXIF pass has not reached it), or the database has no such lens.
pub fn profile_for(cat: &Catalog, path: &str) -> Option<LensProfile> {
    let db = database(&cat.settings().lensfun_folder)?;
    let facts: ExifFacts = serde_json::from_str(cat.photo_record(&storylight_ingest::location::File::parse(path).ok()?).ok()??.exif_json.as_deref()?).ok()?;
    profile_from(&db, &facts)
}

/// The matched profile and the database's name for the lens, whatever the photo's choice is.
pub fn matched(cat: &Catalog, path: &str) -> Option<(LensProfile, String)> {
    let db = database(&cat.settings().lensfun_folder)?;
    let facts: ExifFacts = serde_json::from_str(cat.photo_record(&storylight_ingest::location::File::parse(path).ok()?).ok()??.exif_json.as_deref()?).ok()?;
    let profile = profile_from(&db, &facts)?;
    let name = db.lens_name(facts.model.as_deref()?, facts.lens.as_deref()?)?;
    Some((profile, format!("{name}, lensfun")))
}

/// Whether the correction is on for a photo whose edit chose `own` (None: follow the setting, #688).
pub fn wanted(cat: &Catalog, own: Option<bool>) -> bool {
    own.unwrap_or_else(|| cat.settings().lens_correction_default)
}

/// [`profile_for`] when the correction is on for the photo, else none.
pub fn profile_for_choice(cat: &Catalog, path: &str, own: Option<bool>) -> Option<LensProfile> {
    if wanted(cat, own) { profile_for(cat, path) } else { None }
}

fn profile_from(db: &LensDb, f: &ExifFacts) -> Option<LensProfile> {
    db.profile_for(f.model.as_deref()?, f.lens.as_deref()?, f.focal_mm?, f.aperture?)
}

/// Read the database now, off the interactive path, so the first open finds it ready.
pub fn warm(cat: &Catalog) {
    let _ = database(&cat.settings().lensfun_folder);
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<lensdatabase version="2">
  <camera><maker>Canon</maker><model>Canon EOS R5</model><mount>Canon RF</mount><cropfactor>1</cropfactor></camera>
  <lens><maker>Canon</maker><model>Canon RF 15-35mm f/2.8L IS USM</model><mount>Canon RF</mount><cropfactor>1</cropfactor>
    <calibration><distortion model="poly3" focal="15" k1="0.02"/><distortion model="poly3" focal="35" k1="0.01"/></calibration></lens>
</lensdatabase>"#;

    fn facts(lens: Option<&str>, focal: Option<f32>) -> ExifFacts {
        ExifFacts {
            model: Some("Canon EOS R5".into()),
            lens: lens.map(String::from),
            focal_mm: focal,
            aperture: Some(2.8),
            ..Default::default()
        }
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sl-lens-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_photo_gets_its_lens_profile_from_its_stored_facts() {
        let db = LensDb::parse(XML).unwrap();
        let p = profile_from(&db, &facts(Some("RF15-35mm F2.8 L IS USM"), Some(25.0))).expect("a profile");
        assert!((p.correction.distortion.unwrap().k[0] - 0.015).abs() < 1e-6, "{p:?}");
        assert!(profile_from(&db, &facts(Some("RF28-70mm F2 L USM"), Some(50.0))).is_none(), "a lens not in the database");
    }

    #[test]
    fn a_photo_missing_a_fact_the_lookup_needs_gets_no_correction() {
        let db = LensDb::parse(XML).unwrap();
        assert!(profile_from(&db, &facts(None, Some(25.0))).is_none(), "no lens name");
        assert!(profile_from(&db, &facts(Some("RF15-35mm F2.8 L IS USM"), None)).is_none(), "no focal length");
        assert!(profile_from(&db, &ExifFacts::default()).is_none());
    }

    #[test]
    fn no_folder_an_empty_folder_and_a_missing_one_give_no_database() {
        assert!(database("").is_none());
        assert!(database("   ").is_none());
        let empty = scratch("empty");
        assert!(database(&empty.to_string_lossy()).is_none());
        assert!(database("C:/definitely/not/here").is_none());
        // An empty folder is not remembered: the files put in it later are read.
        std::fs::write(empty.join("canon.xml"), XML).unwrap();
        assert_eq!(database(&empty.to_string_lossy()).map(|d| d.lens_count()), Some(1));
        let _ = std::fs::remove_dir_all(&empty);
    }
}

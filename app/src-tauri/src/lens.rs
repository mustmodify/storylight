//! Lens corrections in the app (#604): the lensfun database read from the folder
//! the user chose (`lensfun_folder`), else from the copy fetched on first use (#1109,
//! `lens_fetch`; none of it is bundled), and the profile a photo's lens gets from
//! the camera facts the catalog already stores.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use storylight_catalog::Catalog;
use storylight_ingest::capture::ExifFacts;
use storylight_pipeline::lensfun::{LensDb, LensProfile};

use crate::applog;
use crate::lens_fetch::{self, Fetch};

/// The database read from one folder, kept until the setting names another one.
/// An unreadable or empty folder is not kept, so adding the files later takes
/// effect on the next open.
static DB: Mutex<Option<(String, Arc<LensDb>)>> = Mutex::new(None);

fn database(folder: &str) -> Option<Arc<LensDb>> {
    database_why(folder).ok()
}

/// [`database`], or why there is none.
fn database_why(folder: &str) -> Result<Arc<LensDb>, Why> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Err(Why::NoDatabase);
    }
    let mut kept = DB.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((f, db)) = kept.as_ref() {
        if f == folder {
            return Ok(db.clone());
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
                return Err(Why::Unreadable(folder.to_string()));
            }
            let db = Arc::new(db);
            *kept = Some((folder.to_string(), db.clone()));
            Ok(db)
        }
        Err(e) => {
            applog::warn("lens", &format!("lensfun folder {folder} not read: {e:#}"));
            Err(Why::Unreadable(folder.to_string()))
        }
    }
}

/// The correction for the photo at `path`, from its stored camera, lens, focal
/// length and aperture: None when no folder is set, the facts are not stored yet
/// (the background EXIF pass has not reached it), or the database has no such lens.
pub fn profile_for(cat: &Catalog, path: &str) -> Option<LensProfile> {
    let db = database(&folder(cat))?;
    let facts: ExifFacts = serde_json::from_str(cat.photo_record(&storylight_ingest::location::File::parse(path).ok()?).ok()??.exif_json.as_deref()?).ok()?;
    profile_from(&db, &facts)
}

/// Why a photo has no lens profile (#1084): the Develop line says which, instead of one answer for all of them.
#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    /// No lensfun folder is set in Settings and no copy has been fetched.
    NoDatabase,
    /// The database is being fetched (#1109).
    Fetching,
    /// The fetch did not arrive; it is tried again at the next start.
    FetchFailed,
    /// The folder the setting names (as the setting spells it) could not be read, or holds no lens profiles.
    Unreadable(String),
    /// The photo's camera facts are not stored yet (the background pass has not reached it).
    NoFacts,
    /// The database has no such camera (as EXIF names it).
    UnknownCamera(String),
    /// The database has no such lens (as EXIF names it; empty when the photo names none).
    UnknownLens(String),
}

impl Why {
    /// The line Develop shows.
    pub fn text(&self) -> String {
        match self {
            Why::NoDatabase => "Lens corrections need the lens database: it is fetched when they are on".to_string(),
            Why::Fetching => "Fetching the lens database…".to_string(),
            Why::FetchFailed => "The lens database could not be fetched: it is tried again when Storylight next starts".to_string(),
            Why::Unreadable(folder) => format!("The lens database in {folder} could not be read"),
            Why::NoFacts => "Reading this photo's camera details…".to_string(),
            Why::UnknownCamera(camera) => format!("No lens data for the {camera}"),
            Why::UnknownLens(lens) if lens.is_empty() => "No profile for this lens".to_string(),
            Why::UnknownLens(lens) => format!("No profile for {lens}"),
        }
    }

    /// A short name of the case, for the page.
    pub fn kind(&self) -> &'static str {
        match self {
            Why::NoDatabase => "no_database",
            Why::Fetching => "fetching",
            Why::FetchFailed => "fetch_failed",
            Why::Unreadable(_) => "unreadable",
            Why::NoFacts => "no_facts",
            Why::UnknownCamera(_) => "unknown_camera",
            Why::UnknownLens(_) => "unknown_lens",
        }
    }

    /// The correction's checkbox is off (disabled) only when the database is read and has no answer for the camera or lens; in the other cases the profile will come.
    pub fn disables(&self) -> bool {
        matches!(self, Why::UnknownCamera(_) | Why::UnknownLens(_))
    }
}

/// The matched profile and the database's name for the lens, whatever the photo's choice is, or why there is none.
pub fn explain(cat: &Catalog, path: &str) -> Result<(LensProfile, String), Why> {
    let exif = storylight_ingest::location::File::parse(path).ok().and_then(|f| cat.photo_record(&f).ok().flatten()).and_then(|r| r.exif_json);
    explain_from(&folder(cat), exif.as_deref()).map_err(|why| while_missing(why, lens_fetch::now()))
}

/// With no database, the reason says where its fetch stands.
fn while_missing(why: Why, fetch: Fetch) -> Why {
    match (why, fetch) {
        (Why::NoDatabase, Fetch::Fetching) => Why::Fetching,
        (Why::NoDatabase, Fetch::Failed) => Why::FetchFailed,
        (why, _) => why,
    }
}

/// The folder the database is read from: the Settings one, else the fetched copy.
fn folder(cat: &Catalog) -> String {
    lens_fetch::folder(&cat.settings().lensfun_folder)
}

/// Is there a database to correct with? The rendered-picture cache keys on it, so pictures drawn before it arrived are drawn again.
pub fn has_database(cat: &Catalog) -> bool {
    !folder(cat).is_empty()
}

/// A photo is about to want lens correction: fetch the database if there is none (#1109). Returns at once.
pub fn fetch_if_needed(cat: &Catalog) {
    lens_fetch::fetch_if_needed(&cat.settings().lensfun_folder);
}

/// [`explain`] from what it reads: the Lensfun folder setting and the photo's stored camera facts.
fn explain_from(folder: &str, exif_json: Option<&str>) -> Result<(LensProfile, String), Why> {
    let db = database_why(folder)?;
    let facts: ExifFacts = exif_json.and_then(|j| serde_json::from_str(j).ok()).ok_or(Why::NoFacts)?;
    let model = facts.model.as_deref().map(str::trim).filter(|m| !m.is_empty()).ok_or(Why::NoFacts)?;
    if db.camera_for(model).is_none() {
        return Err(Why::UnknownCamera(model.to_string()));
    }
    let lens = facts.lens.as_deref().map(str::trim).unwrap_or("");
    let unknown = || Why::UnknownLens(lens.to_string());
    let profile = profile_from(&db, &facts).ok_or_else(unknown)?;
    let name = db.lens_name(model, lens).ok_or_else(unknown)?;
    Ok((profile, format!("{name}, lensfun")))
}

/// Whether the correction is on for a photo whose edit chose `own` (None: follow the setting, #688).
pub fn wanted(cat: &Catalog, own: Option<bool>) -> bool {
    own.unwrap_or_else(|| cat.settings().lens_correction_default)
}

/// [`profile_for`] when the correction is on for the photo, else none.
pub fn profile_for_choice(cat: &Catalog, path: &str, own: Option<bool>) -> Option<LensProfile> {
    if !wanted(cat, own) {
        return None;
    }
    fetch_if_needed(cat);
    profile_for(cat, path)
}

fn profile_from(db: &LensDb, f: &ExifFacts) -> Option<LensProfile> {
    db.profile_for(f.model.as_deref()?, f.lens.as_deref()?, f.focal_mm?, f.aperture?)
}

/// Read the database now, off the interactive path, so the first open finds it ready.
pub fn warm(cat: &Catalog) {
    let _ = database(&folder(cat));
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

    /// #1084: each reason a photo has no profile says itself, and the case with one says the database's name for the lens.
    #[test]
    fn a_photo_without_a_profile_says_why_in_each_case() {
        let json = |model: Option<&str>, lens: Option<&str>| serde_json::to_string(&ExifFacts { model: model.map(String::from), lens: lens.map(String::from), focal_mm: Some(25.0), aperture: Some(2.8), ..Default::default() }).unwrap();
        let good = json(Some("Canon EOS R5"), Some("RF15-35mm F2.8 L IS USM"));
        let dir = scratch("why");
        std::fs::write(dir.join("canon.xml"), XML).unwrap();
        let folder = dir.to_string_lossy().to_string();
        // no folder set
        assert_eq!(explain_from("", Some(&good)).unwrap_err(), Why::NoDatabase);
        assert_eq!(explain_from("  ", Some(&good)).unwrap_err(), Why::NoDatabase);
        // a folder that is missing, and one with no XML in it: the folder is named as the setting spells it
        assert_eq!(explain_from("C:/definitely/not/here", Some(&good)).unwrap_err(), Why::Unreadable("C:/definitely/not/here".into()));
        let empty = scratch("why-empty");
        let e = explain_from(&empty.to_string_lossy(), Some(&good)).unwrap_err();
        assert_eq!(e, Why::Unreadable(empty.to_string_lossy().to_string()));
        assert!(e.text().contains(&*empty.to_string_lossy()) && e.text().contains("could not be read"), "{}", e.text());
        // the camera facts are not stored yet, or unreadable
        assert_eq!(explain_from(&folder, None).unwrap_err(), Why::NoFacts);
        assert_eq!(explain_from(&folder, Some("not json")).unwrap_err(), Why::NoFacts);
        assert_eq!(explain_from(&folder, Some(&json(None, Some("RF15-35mm F2.8 L IS USM")))).unwrap_err(), Why::NoFacts);
        // the database is read and has no such camera, or no such lens (named as EXIF names it)
        let cam = explain_from(&folder, Some(&json(Some("Nikon Z 9"), Some("RF15-35mm F2.8 L IS USM")))).unwrap_err();
        assert_eq!(cam.text(), "No lens data for the Nikon Z 9");
        let lens = explain_from(&folder, Some(&json(Some("Canon EOS R5"), Some("RF28-70mm F2 L USM")))).unwrap_err();
        assert_eq!(lens.text(), "No profile for RF28-70mm F2 L USM");
        // found: the database's name, as before
        let (_, name) = explain_from(&folder, Some(&good)).unwrap();
        assert_eq!(name, "Canon RF 15-35mm f/2.8L IS USM, lensfun");
        // only the last two switch the checkbox off
        assert!(cam.disables() && lens.disables());
        assert!(![Why::NoDatabase, Why::Unreadable("x".into()), Why::NoFacts].iter().any(|w| w.disables()));
        assert_eq!(Why::NoDatabase.text(), "Lens corrections need the lens database: it is fetched when they are on");
        // #1109: while there is no database the reason says where the fetch stands; other reasons stand as they are
        assert_eq!(while_missing(Why::NoDatabase, Fetch::Idle), Why::NoDatabase);
        assert_eq!(while_missing(Why::NoDatabase, Fetch::Fetching).text(), "Fetching the lens database…");
        assert_eq!(while_missing(Why::NoDatabase, Fetch::Failed).kind(), "fetch_failed");
        assert_eq!(while_missing(Why::NoFacts, Fetch::Failed), Why::NoFacts);
        assert!(!Why::Fetching.disables() && !Why::FetchFailed.disables());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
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

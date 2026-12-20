//! What a reply says about a photo or a folder (#1070 A3, Tech Lead 4596): the page never splits, joins or restyles a path, so every reply that carries one carries
//! three things (`name` is never a location field: it keeps its row's meaning, a collection's own name for one), built here and nowhere else, only from a [`File`] or a [`Folder`]:
//! - `path`: the key, unchanged (what the page sends back);
//! - `shown`: the platform's own form (Windows form on Windows, Unix on Linux, a URL as written), the one way a place becomes text for a person;
//! - `leaf`: the last part (a file's name; a folder's last part, or the whole shown form for a root).
//!
//! An object that carries a SECOND location adds `<field>_shown` and `<field>_leaf` beside the `<field>` it already has (a cover, a collection); there is no bare
//! `shown` for a second path and no nesting. Additive only: no field a page reads is removed.

use serde::Serialize;
use serde_json::{Map, Value};

use crate::location::{File, Folder};

/// The three facts, ready to flatten into a reply struct (`#[serde(flatten)] place: Place`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Place {
    pub path: String,
    pub shown: String,
    pub leaf: String,
}

impl Place {
    pub fn of_file(file: &File) -> Place {
        Place { path: file.key(), shown: file.to_string(), leaf: file.name().to_string() }
    }

    pub fn of_folder(folder: &Folder) -> Place {
        let shown = folder.to_string();
        let leaf = folder.name().map(str::to_string).unwrap_or_else(|| shown.clone());
        Place { path: folder.key(), shown, leaf }
    }

    /// A photo's place from the text a reply already holds; None when the text is no place (the reply then has no `shown`, and the page shows the text it has).
    pub fn file_text(text: &str) -> Option<Place> {
        File::parse(text).ok().map(|f| Place::of_file(&f))
    }

    pub fn folder_text(text: &str) -> Option<Place> {
        Folder::parse(text).ok().map(|f| Place::of_folder(&f))
    }

    /// Put this place into a reply object that already holds the key. `field` None: the object's own location (`shown`, `leaf`; its `path` stays as it is).
    /// `field` Some("cover"): a second location (`cover_shown`, `cover_leaf`; the `cover` key stays as it is).
    pub fn put_into(&self, obj: &mut Map<String, Value>, field: Option<&str>) {
        let (shown, leaf) = match field {
            None => ("shown".to_string(), "leaf".to_string()),
            Some(f) => (format!("{f}_shown"), format!("{f}_leaf")),
        };
        obj.insert(shown, Value::String(self.shown.clone()));
        obj.insert(leaf, Value::String(self.leaf.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_says_its_key_its_shown_form_and_its_leaf() {
        let p = Place::of_file(&File::parse(r"C:\Shoot\IMG_1.CR3").unwrap());
        assert_eq!((p.path.as_str(), p.leaf.as_str()), ("c:/shoot/img_1.cr3", "IMG_1.CR3"));
        assert!(!p.shown.is_empty() && p.shown.ends_with("IMG_1.CR3"), "{}", p.shown);
    }

    #[test]
    fn a_folder_names_its_last_part_and_a_root_names_itself() {
        let f = Place::of_folder(&Folder::parse(r"E:\Photos\Shoot\").unwrap());
        assert_eq!(f.leaf, "Shoot");
        let root = Place::of_folder(&Folder::parse(r"E:\").unwrap());
        assert_eq!(root.leaf, root.shown, "a drive root has no last part: it names itself");
    }

    #[test]
    fn text_that_is_no_place_gives_none() {
        assert!(Place::file_text("").is_none());
    }

    #[test]
    fn a_second_location_gets_prefixed_fields_and_leaves_its_key_alone() {
        let mut obj = Map::new();
        obj.insert("path".into(), Value::String("c:/shoot".into()));
        obj.insert("cover".into(), Value::String("c:/shoot/a.cr3".into()));
        Place::folder_text(r"C:\Shoot").unwrap().put_into(&mut obj, None);
        Place::file_text("c:/shoot/a.cr3").unwrap().put_into(&mut obj, Some("cover"));
        let keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        for k in ["path", "shown", "leaf", "cover", "cover_shown", "cover_leaf"] {
            assert!(keys.contains(&k), "{k} in {keys:?}");
        }
        assert_eq!(obj["path"], "c:/shoot", "the key is not rewritten");
        assert_eq!(obj["cover_leaf"], "a.cr3");
        assert!(!keys.contains(&"cover_path"), "no bare duplicate of the key");
    }

    /// The reply struct form: flattened beside the object's own fields.
    #[test]
    fn a_reply_struct_flattens_it() {
        #[derive(Serialize)]
        struct Row {
            #[serde(flatten)]
            place: Place,
            flag: i8,
        }
        let v = serde_json::to_value(Row { place: Place::of_file(&File::parse("c:/s/a.cr3").unwrap()), flag: 1 }).unwrap();
        assert_eq!(v["leaf"], "a.cr3");
        assert_eq!(v["path"], "c:/s/a.cr3");
        assert_eq!(v["flag"], 1);
    }
}

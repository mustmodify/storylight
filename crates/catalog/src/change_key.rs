//! The key of a `last_change` row (#1070 A2d): what a change in the history is about. Most of them are a photo; the rest are a stack (`stack:<uuid>`), a grouping's name
//! (`name:<grouping key>`), a collection's order or cover (`order:` / `cover:` + the collection's key), an HDR merge (`hdr:<merge>`), a label slot (`labelname:<slot>`) and
//! a collection itself. It is NOT always a place, so it is not a `File`: a newtype over the stored text, made only by the constructors below, so no raw path text reaches
//! the change history. The stored text is exactly what it always was (the tests below pin each constructor's text), and a history entry's JSON is unchanged (`transparent`).

use serde::{Deserialize, Serialize};
use storylight_ingest::location::File;

use crate::pathkey;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ChangeKey(String);

impl ChangeKey {
    /// A photo: its key.
    pub fn photo(file: &File) -> ChangeKey {
        ChangeKey(file.key())
    }

    /// A photo whose path an [`Op`](crate::Op) carries as text (the op is stored, so it holds text): parsed here, once. Text that is no place keeps its own text, so a
    /// history entry written with it still guards what it guarded.
    pub fn photo_text(text: &str) -> ChangeKey {
        match File::parse(text) {
            Ok(f) => ChangeKey::photo(&f),
            Err(_) => ChangeKey(text.to_string()),
        }
    }

    /// A collection itself (its add, rename, removal, privacy and status): the collection's canonical key.
    pub fn collection(path: &str) -> ChangeKey {
        ChangeKey(pathkey::canon(path))
    }

    /// A stack: `stack:<uuid>`.
    pub fn stack(uuid: &str) -> ChangeKey {
        ChangeKey(format!("stack:{uuid}"))
    }

    /// A grouping's name: `name:<grouping key>`.
    pub fn name(grouping_key: &str) -> ChangeKey {
        ChangeKey(format!("name:{grouping_key}"))
    }

    /// A collection's order: `order:<collection key>`.
    pub fn order(collection: &str) -> ChangeKey {
        ChangeKey(format!("order:{}", pathkey::canon(collection)))
    }

    /// A collection's cover: `cover:<collection key>`.
    pub fn cover(collection: &str) -> ChangeKey {
        ChangeKey(format!("cover:{}", pathkey::canon(collection)))
    }

    /// An HDR merge's mosaic: `hdr:<merge>`.
    pub fn hdr(merge: &str) -> ChangeKey {
        ChangeKey(format!("hdr:{merge}"))
    }

    /// A colour label's name: `labelname:<slot>`.
    pub fn label_name(slot: u8) -> ChangeKey {
        ChangeKey(format!("labelname:{slot}"))
    }

    /// The stored text (for the table and for showing).
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ChangeKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stored text of every constructor: a change here would silently stop old history entries from guarding anything.
    #[test]
    fn each_constructor_makes_the_text_the_catalog_always_stored() {
        assert_eq!(ChangeKey::photo(&File::parse(r"C:\Shoot\IMG_1.CR3").unwrap()).as_str(), "c:/shoot/img_1.cr3");
        assert_eq!(ChangeKey::photo_text(r"C:\Shoot\IMG_1.CR3").as_str(), "c:/shoot/img_1.cr3");
        assert_eq!(ChangeKey::photo_text("c:/shoot/img_1.cr3").as_str(), "c:/shoot/img_1.cr3", "a stored key parses to itself");
        assert_eq!(ChangeKey::photo_text("").as_str(), "", "text that is no place keeps its text");
        assert_eq!(ChangeKey::collection(r"C:\Shoot\").as_str(), "c:/shoot");
        assert_eq!(ChangeKey::stack("u-1").as_str(), "stack:u-1");
        assert_eq!(ChangeKey::name("c:/shoot|a.cr3").as_str(), "name:c:/shoot|a.cr3");
        assert_eq!(ChangeKey::order("C:/Shoot").as_str(), "order:c:/shoot");
        assert_eq!(ChangeKey::cover(r"C:\Shoot\").as_str(), "cover:c:/shoot");
        assert_eq!(ChangeKey::hdr("m-0123").as_str(), "hdr:m-0123");
        assert_eq!(ChangeKey::label_name(3).as_str(), "labelname:3");
    }

    /// A history entry's JSON is the bare text, as before.
    #[test]
    fn it_is_stored_as_the_bare_text() {
        let k = ChangeKey::order("C:/Shoot");
        assert_eq!(serde_json::to_string(&k).unwrap(), "\"order:c:/shoot\"");
        assert_eq!(serde_json::from_str::<ChangeKey>("\"stack:u\"").unwrap(), ChangeKey::stack("u"));
    }
}

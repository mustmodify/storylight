//! A **MediaResource** (#1137, docs/design/media-resource-plan.md): a folder the user set up in Settings > Organize > Folders, "a root path under which
//! we may store and list and read and write folders and photos" (JW). The word is for code and docs; on screen the list is **Folders**. A memory card is
//! not one (the plan says why): it stays [`crate::Device`].

use serde::{Deserialize, Serialize};

/// One folder of the list: its path, its name, what below it is skipped or born Sensitive, and whether it is read only.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct MediaResource {
    /// The folder.
    pub path: String,
    /// What the Library calls it.
    pub name: String,
    /// Folders below it the walk does not enter (JW: the 2026 leftovers). A year folder the default import folder also has is skipped as well, when the walk runs.
    pub exclude: Vec<String>,
    /// Folders below it whose collections are registered SENSITIVE (#707) as the walk finds them, themselves and everything under them, so they
    /// never show on Home, in search or in Print until the user changes it.
    pub sensitive: Vec<String>,
    /// Storylight writes nothing in this folder (#896, JW's Read-only box): no sidecars, no moves or HDR output, nothing at all but Delete's holding folder,
    /// and imports cannot go into it. Off unless set, for a folder that comes from an Overflow place too.
    pub read_only: bool,
    /// "Add new folders automatically" (#1138, JW 468: ticked unless unticked, for folders set up before it too).
    pub add_new: bool,
}

impl Default for MediaResource {
    fn default() -> Self {
        MediaResource { path: String::new(), name: String::new(), exclude: Vec::new(), sensitive: Vec::new(), read_only: false, add_new: true }
    }
}

impl MediaResource {
    /// A writable folder at `path`, with no rules.
    pub fn at(path: impl Into<String>) -> Self {
        MediaResource { path: path.into(), ..Self::default() }
    }

    /// A read-only folder at `path`, with no rules.
    pub fn read_only_at(path: impl Into<String>) -> Self {
        MediaResource { read_only: true, ..Self::at(path) }
    }
}

//! In-camera multiple exposures (#716): which photos they are, for the cache keys.
//!
//! A Canon blends several exposures into one frame with its white balance already applied (#712), and the decode takes
//! it out again (`pipeline::rawread`). A picture cached before that is violet, and a key made of the file alone cannot
//! tell it from the new one. So a photo that IS a multiple exposure adds [`marker`] to its thumbnail and rendered-picture
//! keys: an old copy misses and is redrawn, and so is every copy made under an older rule once [`RULE`] is raised. The
//! keys of every other photo stay what they were.
//!
//! The fact itself is stored with the photo's camera facts (`ExifFacts::multi_exposure`); this is the in-memory set of
//! the photos that have it, filled from the catalog at start and by each EXIF read, because a key is made from a path
//! with no catalog in reach.

use std::collections::HashSet;
use std::sync::{OnceLock, RwLock};

use crate::pathkey;

/// The rule that takes the baked-in white balance out of a multiple exposure. Raise it when that rule changes, and every
/// picture drawn under the old one is redrawn.
pub const RULE: u32 = 1;

fn set() -> &'static RwLock<HashSet<String>> {
    static SET: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(Default::default)
}

/// These photos are multiple exposures.
pub fn mark<I: IntoIterator<Item = S>, S: AsRef<str>>(paths: I) {
    let mut s = set().write().unwrap_or_else(|e| e.into_inner());
    for p in paths {
        s.insert(pathkey::canon(p.as_ref()));
    }
}

/// What a multiple exposure's cache keys take in besides the file: `None` for any other photo.
pub fn marker(path: &str) -> Option<[u8; 12]> {
    let is = set().read().unwrap_or_else(|e| e.into_inner()).contains(&pathkey::canon(path));
    is.then(|| {
        let mut m = *b"unbake\0\0\0\0\0\0";
        m[8..12].copy_from_slice(&RULE.to_le_bytes());
        m
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a marked photo's keys change; a normal photo's are what they were.
    #[test]
    fn only_a_marked_photo_has_a_marker() {
        let (blended, normal) = ("C:/sl-multiexp-test/_T1A1177.CR3", "C:/sl-multiexp-test/_T1A1176.CR3");
        assert_eq!(marker(blended), None);
        mark([blended]);
        assert!(marker(blended).is_some(), "now marked");
        assert!(marker(&blended.to_lowercase()).is_some(), "however its path is spelled");
        assert_eq!(marker(normal), None, "its neighbour is not");
    }
}

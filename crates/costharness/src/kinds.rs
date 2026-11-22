//! The kinds of background work the harness measures (#980), each a thin call into the crate that does the work in the app. A kind reads
//! photos only (never writes beside them); what it caches goes where the environment says AppData is, which the harness has pointed at
//! its scratch folder.

use crate::runner::Kind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The photos the runs read: every photo file under the folders given, sorted, and the raws among them. An item's number picks one
/// (wrapping round when a run's slice is past the end, so a small folder still feeds ten slices).
pub struct Photos {
    all: Vec<String>,
    raws: Vec<String>,
}

impl Photos {
    pub fn scan(dirs: &[PathBuf]) -> anyhow::Result<Photos> {
        fn walk(dir: &Path, depth: usize, out: &mut Vec<String>) -> anyhow::Result<()> {
            for entry in std::fs::read_dir(dir).map_err(|e| anyhow::anyhow!("cannot read {}: {e}", dir.display()))? {
                let path = entry?.path();
                if path.is_dir() {
                    if depth < 16 {
                        walk(&path, depth + 1, out)?;
                    }
                } else if is_photo(&path) {
                    out.push(path.to_string_lossy().into_owned());
                }
            }
            Ok(())
        }
        let mut all = Vec::new();
        for d in dirs {
            walk(d, 0, &mut all)?;
        }
        anyhow::ensure!(!all.is_empty(), "no photo found under {dirs:?}");
        all.sort();
        all.dedup();
        let raws = all.iter().filter(|p| storylight_ingest::is_raw_path(Path::new(p))).cloned().collect();
        Ok(Photos { all, raws })
    }
    pub fn len(&self) -> usize {
        self.all.len()
    }
    pub fn raw_count(&self) -> usize {
        self.raws.len()
    }
    pub fn pick(&self, i: usize) -> &str {
        &self.all[i % self.all.len()]
    }
    pub fn pick_raw(&self, i: usize) -> &str {
        &self.raws[i % self.raws.len()]
    }
}

fn is_photo(p: &Path) -> bool {
    storylight_ingest::is_raw_path(p)
        || p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["jpg", "jpeg", "png", "tif", "tiff"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Every kind's name, in the order they run.
pub const NAMES: [&str; 8] = ["thumb", "preview", "exif", "sharpness", "stackscore", "fingerprint", "embed", "develop-decode"];

/// The kind called `name`, or None for a name nobody knows.
pub fn build(name: &str, photos: &Arc<Photos>) -> Option<Box<dyn Kind>> {
    let (name, work, prep): (&'static str, Work, Prep) = match name {
        // 320 px: the size of the thumbnails the grid and the rendered fill make
        "thumb" => ("thumb", |p, i| storylight_ingest::thumbnail_jpeg(p.pick(i), 320).map(|_| ()), no_prep),
        "preview" => ("preview", |p, i| storylight_ingest::preview_rgba8(p.pick(i)).map(|_| ()), no_prep),
        "exif" => ("exif", |p, i| {
            let _ = storylight_ingest::capture::read_exif(Path::new(p.pick(i)));
            Ok(())
        }, no_prep),
        "sharpness" => ("sharpness", |p, i| {
            let _ = storylight_library::assess_sharpness(p.pick(i));
            Ok(())
        }, no_prep),
        // an item is one stack of six frames, ranked together as the app ranks a stack
        "stackscore" => ("stackscore", |p, i| {
            let frames: Vec<(String, Option<i64>)> = (0..6).map(|j| (p.pick(i * 6 + j).to_string(), None)).collect();
            let _ = storylight_library::rank_stack(&frames);
            Ok(())
        }, no_prep),
        // the grouping pass's per-frame cost: the signature of one frame
        "fingerprint" => ("fingerprint", |p, i| {
            let _ = storylight_library::fingerprint_frame(Path::new(p.pick(i)));
            Ok(())
        }, no_prep),
        "embed" => ("embed", |p, i| {
            let path = p.pick(i);
            let rgb = storylight_ingest::preview_rgb_full(path)?;
            storylight_library::describe::embed_of_decoded(&path.to_lowercase(), &rgb).map(|_| ()).map_err(|e| anyhow::anyhow!(e))
        }, |_| {
            let probe = image::RgbImage::new(64, 64);
            storylight_library::describe::embed_of_decoded("probe", &probe)
                .map(|_| ())
                .map_err(|e| anyhow::anyhow!("the image model cannot run here ({e}); set STORYLIGHT_MODELS to the folder with the models"))
        }),
        "develop-decode" => ("develop-decode", |p, i| {
            storylight_pipeline::Viewport::decode_raw(Path::new(p.pick_raw(i)), None, &storylight_pipeline::CancelFlag::default(), true).map(|_| ())
        }, |p| {
            anyhow::ensure!(p.raw_count() > 0, "the Develop decode needs a raw among the photos and there is none");
            Ok(())
        }),
        _ => return None,
    };
    Some(Box::new(Simple { name, photos: photos.clone(), work, prep }))
}

type Work = fn(&Photos, usize) -> anyhow::Result<()>;
type Prep = fn(&Photos) -> anyhow::Result<()>;

fn no_prep(_: &Photos) -> anyhow::Result<()> {
    Ok(())
}

/// A kind that is one function over the photos. Workers are what the app's library work runs with.
struct Simple {
    name: &'static str,
    photos: Arc<Photos>,
    work: Work,
    prep: Prep,
}

impl Kind for Simple {
    fn name(&self) -> &'static str {
        self.name
    }
    fn workers(&self) -> usize {
        storylight_library::work::default_workers()
    }
    fn prepare(&self) -> anyhow::Result<()> {
        (self.prep)(&self.photos)
    }
    fn run_item(&self, global_index: usize) -> anyhow::Result<()> {
        (self.work)(&self.photos, global_index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-costharness-kinds-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn jpeg(path: &Path, seed: u8) {
        let img = image::RgbImage::from_fn(96, 64, |x, y| image::Rgb([(x as u8).wrapping_mul(3).wrapping_add(seed), (y as u8).wrapping_mul(4), seed]));
        img.save(path).unwrap();
    }

    #[test]
    fn the_photos_are_found_under_the_folders_sorted_and_the_raws_are_told_apart() {
        let d = tmp("scan");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        jpeg(&d.join("b.jpg"), 1);
        jpeg(&d.join("sub").join("a.jpg"), 2);
        std::fs::write(d.join("c.cr3"), b"not really a raw").unwrap();
        std::fs::write(d.join("notes.txt"), b"x").unwrap();
        let p = Photos::scan(&[d.clone()]).unwrap();
        assert_eq!(p.len(), 3, "two jpegs and a raw; the text file is not a photo");
        assert_eq!(p.raw_count(), 1);
        assert!(p.pick_raw(0).ends_with("c.cr3"));
        let names: Vec<&str> = (0..3).map(|i| p.pick(i)).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        assert_eq!(p.pick(3), p.pick(0), "past the end wraps round");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_with_no_photo_is_an_error() {
        let d = tmp("none");
        assert!(Photos::scan(&[d.clone()]).is_err());
        assert!(Photos::scan(&[d.join("missing")]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn every_name_builds_a_kind_with_that_name_and_an_unknown_one_does_not() {
        let d = tmp("names");
        jpeg(&d.join("a.jpg"), 3);
        let photos = Arc::new(Photos::scan(&[d.clone()]).unwrap());
        for n in NAMES {
            let k = build(n, &photos).unwrap_or_else(|| panic!("{n} builds"));
            assert_eq!(k.name(), n);
            assert!(k.workers() >= 1);
        }
        assert!(build("nope", &photos).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_file_only_kinds_do_their_work_on_a_jpeg() {
        let d = tmp("run");
        // what these cache lands in the test's own folder, never the real one
        let _cache = storylight_ingest::localdata::redirect_local_data(tmp("cache"));
        for i in 0..7u8 {
            jpeg(&d.join(format!("p{i}.jpg")), i * 20);
        }
        let photos = Arc::new(Photos::scan(&[d.clone()]).unwrap());
        for n in ["thumb", "exif", "sharpness", "stackscore", "fingerprint"] {
            let k = build(n, &photos).unwrap();
            k.prepare().unwrap_or_else(|e| panic!("{n}: {e:#}"));
            for i in 0..3 {
                k.run_item(i).unwrap_or_else(|e| panic!("{n} item {i}: {e:#}"));
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_develop_decode_needs_a_raw_and_says_so() {
        let d = tmp("noraw");
        jpeg(&d.join("a.jpg"), 3);
        let photos = Arc::new(Photos::scan(&[d.clone()]).unwrap());
        let e = build("develop-decode", &photos).unwrap().prepare().unwrap_err();
        assert!(format!("{e:#}").contains("raw"), "{e:#}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

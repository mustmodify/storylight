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
    /// Up to `n` photos spread evenly over the list, each at least `min_bytes` long (what a read probe reads blocks from).
    pub fn sample(&self, n: usize, min_bytes: u64) -> Vec<PathBuf> {
        let big: Vec<&String> = self.all.iter().filter(|p| std::fs::metadata(p).map(|m| m.len() >= min_bytes).unwrap_or(false)).collect();
        let take = n.min(big.len());
        (0..take).map(|i| PathBuf::from(big[i * big.len() / take])).collect()
    }
    pub fn first_raw(&self) -> Option<PathBuf> {
        self.raws.first().map(PathBuf::from)
    }
}

fn is_photo(p: &Path) -> bool {
    storylight_ingest::is_raw_path(p)
        || p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["jpg", "jpeg", "png", "tif", "tiff"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Every kind's name, in the order they run.
pub const NAMES: [&str; 9] = ["thumb", "preview", "exif", "sharpness", "stackscore", "fingerprint", "embed", "develop-decode", "render-fill"];

/// The kind called `name`, or None for a name nobody knows.
pub fn build(name: &str, photos: &Arc<Photos>) -> Option<Box<dyn Kind>> {
    if let Some(&(name, workers)) = SCALE_NAMES.iter().find(|(n, _)| *n == name) {
        return Some(Box::new(Scaled { name, workers, photos: photos.clone() }));
    }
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
        // what the render fill does for a photo: decode the raw, draw it on a GPU device of its own, read it back at 2560 (the app's fill)
        "render-fill" => ("render-fill", |p, i| {
            let decoded = storylight_pipeline::Viewport::decode_raw(Path::new(p.pick_raw(i)), None, &storylight_pipeline::CancelFlag::default(), true)?;
            let mut vp = storylight_pipeline::Viewport::new_offscreen(1024, 1024, wgpu::TextureFormat::Rgba8Unorm)?;
            vp.load_decoded(&decoded)?;
            vp.export_fit_rgb8(2560)?;
            Ok(())
        }, |p| {
            anyhow::ensure!(p.raw_count() > 0, "the render fill needs a raw among the photos and there is none");
            storylight_pipeline::Viewport::new_offscreen(64, 64, wgpu::TextureFormat::Rgba8Unorm).map(|_| ()).map_err(|e| anyhow::anyhow!("no GPU device here: {e:#}"))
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
    /// A fill takes seconds an item (a device, shaders, a GPU read-back): 1,000 of them would be hours a run.
    fn max_items(&self) -> Option<usize> {
        (self.name == "render-fill").then_some(30)
    }
    fn run_item(&self, global_index: usize) -> anyhow::Result<()> {
        (self.work)(&self.photos, global_index)
    }
}

/// The thumbnail kind at a set number of workers, to find where its throughput stops rising (#983 D0): the same item as `thumb`, run on 1, 2, 4, 6, 8
/// and 12 workers. Not among the default kinds (six more kinds would double a full run); named with `--kinds`, or all six as `--kinds thumb-scale`.
/// Run it with `--priority normal`: the app's thumbnails decode at normal priority (they run on the request's blocking thread), not the chore pool's lowest.
/// One run per drive the photos are on: point `--photos` at a folder of each (the per-disk read rows say which drive each run read).
pub const SCALE_NAMES: [(&str, usize); 6] = [("thumb-w1", 1), ("thumb-w2", 2), ("thumb-w4", 4), ("thumb-w6", 6), ("thumb-w8", 8), ("thumb-w12", 12)];

struct Scaled {
    name: &'static str,
    workers: usize,
    photos: Arc<Photos>,
}

impl Kind for Scaled {
    fn name(&self) -> &'static str {
        self.name
    }
    fn workers(&self) -> usize {
        self.workers
    }
    fn run_item(&self, global_index: usize) -> anyhow::Result<()> {
        storylight_ingest::thumbnail_jpeg(self.photos.pick(global_index), 320).map(|_| ())
    }
}

/// `--kinds` as named, with `thumb-scale` standing for the six worker counts.
pub fn expand_kinds(wanted: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for k in wanted {
        if k == "thumb-scale" {
            out.extend(SCALE_NAMES.iter().map(|(n, _)| n.to_string()));
        } else {
            out.push(k.clone());
        }
    }
    out
}

/// Every kind there is: the file kinds, then the catalog kinds.
pub fn all_names() -> Vec<&'static str> {
    NAMES.iter().chain(CATALOG_NAMES.iter()).copied().collect()
}

/// The kinds that write to the catalog, each one transaction per item as a click in the app is.
pub const CATALOG_NAMES: [&str; 4] = ["flag-write", "score-write", "label-write", "caption-write"];

/// A throwaway catalog in `dir`, never the real one, with a collection and the rows the catalog kinds write to.
pub fn make_catalog(dir: &Path) -> anyhow::Result<Arc<storylight_catalog::Catalog>> {
    use storylight_catalog::{Actor, Catalog, SeqId};
    std::fs::create_dir_all(dir)?;
    let cat = Catalog::open_at(&dir.join("cost.slcat"), None)?.0;
    cat.collection_add(CAT_DIR, "cost", "registered")?;
    // the rows the writes land on, as a collection that was loaded has
    cat.transaction(|tx| {
        for i in 0..CAT_ROWS {
            tx.set_flag(&storylight_ingest::location::File::parse(&cat_path(i)).unwrap(), 0, Actor::Import, SeqId::next())?;
        }
        Ok(())
    })?;
    Ok(Arc::new(cat))
}

const CAT_DIR: &str = "C:/cost-harness/shoot";
const CAT_ROWS: usize = 2000;

fn cat_path(i: usize) -> String {
    format!("{CAT_DIR}/IMG_{:05}.cr3", i % CAT_ROWS)
}

pub fn build_catalog(name: &str, cat: &Arc<storylight_catalog::Catalog>) -> Option<Box<dyn Kind>> {
    use storylight_catalog::{Actor, SeqId};
    type Op = fn(&storylight_catalog::CatalogTx, usize) -> anyhow::Result<()>;
    let (name, op): (&'static str, Op) = match name {
        "flag-write" => ("flag-write", |tx, i| tx.set_flag(&storylight_ingest::location::File::parse(&cat_path(i)).unwrap(), if i % 2 == 0 { 1 } else { -1 }, Actor::User, SeqId::next())),
        "score-write" => ("score-write", |tx, i| tx.set_score(&storylight_ingest::location::File::parse(&cat_path(i))?, Some((i % 100) as u16))),
        "label-write" => ("label-write", |tx, i| tx.set_label(&storylight_ingest::location::File::parse(&cat_path(i))?, Some((i % 4) as u8 + 1))),
        "caption-write" => ("caption-write", |tx, i| tx.set_caption(&storylight_ingest::location::File::parse(&cat_path(i)).unwrap(), Some("a caption of the usual length, a sentence or two about the photo"))),
        _ => return None,
    };
    Some(Box::new(CatalogKind { name, cat: cat.clone(), op }))
}

struct CatalogKind {
    name: &'static str,
    cat: Arc<storylight_catalog::Catalog>,
    op: fn(&storylight_catalog::CatalogTx, usize) -> anyhow::Result<()>,
}

impl Kind for CatalogKind {
    fn name(&self) -> &'static str {
        self.name
    }
    /// One writer: the catalog has one write connection, and the app's writes to it go one at a time.
    fn workers(&self) -> usize {
        1
    }
    fn run_item(&self, i: usize) -> anyhow::Result<()> {
        self.cat.transaction(|tx| (self.op)(tx, i))?;
        Ok(())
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
    fn a_sample_is_spread_over_the_list_and_only_takes_files_of_the_size_asked_for() {
        let d = tmp("sample");
        for i in 0..10u8 {
            let p = d.join(format!("p{i:02}.bin.jpg"));
            std::fs::write(&p, vec![i; if i % 2 == 0 { 3000 } else { 100 }]).unwrap();
        }
        let photos = Photos::scan(&[d.clone()]).unwrap();
        let s = photos.sample(3, 2000);
        assert_eq!(s.len(), 3, "{s:?}");
        assert!(s.iter().all(|p| std::fs::metadata(p).unwrap().len() >= 2000));
        assert!(s.windows(2).all(|w| w[0] < w[1]), "distinct, in list order");
        assert_eq!(photos.sample(50, 2000).len(), 5, "no more than there are");
        assert!(photos.sample(0, 0).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_render_fill_needs_a_raw_and_says_so() {
        let d = tmp("nofill");
        jpeg(&d.join("a.jpg"), 3);
        let photos = Arc::new(Photos::scan(&[d.clone()]).unwrap());
        let e = build("render-fill", &photos).unwrap().prepare().unwrap_err();
        assert!(format!("{e:#}").contains("raw"), "{e:#}");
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
    fn the_thumbnail_scaling_kinds_run_the_thumbnail_on_their_own_worker_counts() {
        let d = tmp("scale");
        let _cache = storylight_ingest::localdata::redirect_local_data(tmp("scache"));
        for i in 0..4u8 {
            jpeg(&d.join(format!("s{i}.jpg")), i * 30);
        }
        let photos = Arc::new(Photos::scan(&[d.clone()]).unwrap());
        for (n, w) in SCALE_NAMES {
            let k = build(n, &photos).unwrap_or_else(|| panic!("{n} builds"));
            assert_eq!((k.name(), k.workers()), (n, w));
            k.run_item(1).unwrap_or_else(|e| panic!("{n}: {e:#}"));
        }
        assert!(!all_names().iter().any(|n| n.starts_with("thumb-w")), "they are named, not run by default");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn thumb_scale_stands_for_the_six_worker_counts_and_other_names_pass_through() {
        let got = expand_kinds(&["exif".to_string(), "thumb-scale".to_string(), "thumb".to_string()]);
        let mut want = vec!["exif".to_string()];
        want.extend(SCALE_NAMES.iter().map(|(n, _)| n.to_string()));
        want.push("thumb".to_string());
        assert_eq!(got, want);
        assert_eq!(expand_kinds(&[]), Vec::<String>::new());
    }

    #[test]
    fn the_catalog_kinds_write_to_a_throwaway_catalog_one_transaction_per_item() {
        let d = tmp("catalog");
        let cat = make_catalog(&d).unwrap();
        assert!(d.join("cost.slcat").is_file(), "the catalog is in the folder given");
        for n in CATALOG_NAMES {
            let k = build_catalog(n, &cat).unwrap_or_else(|| panic!("{n} builds"));
            assert_eq!(k.name(), n);
            k.prepare().unwrap();
            let before = cat.transactions();
            for i in 0..5 {
                k.run_item(i).unwrap_or_else(|e| panic!("{n} item {i}: {e:#}"));
            }
            assert_eq!(cat.transactions() - before, 5, "{n}: one transaction per item");
        }
        assert!(build_catalog("nope", &cat).is_none());
        drop(cat);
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

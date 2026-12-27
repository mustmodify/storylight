//! Edits and flags following a photo moved outside the app (#1157 slice 3, JW 476a): only onto exactly one identical file, with the
//! old one gone; any doubt, nothing. `storylight_catalog`'s carry finds the pairs; this records them as one history step, so undo
//! takes them back.

use std::collections::BTreeMap;

use storylight_catalog::{ops::By, Actor, Catalog, MovedBack, Op, SeqId};

use crate::commands::{history, Recorded};

/// The command the step is recorded under.
const CARRY: &str = "photo.carry";

/// What one pass did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Carried {
    pub kept: usize,
    pub differing: usize,
    /// The notice bar's words for photos back where they were with edits on both sides, for those not said before.
    pub back: Vec<String>,
}

impl Carried {
    /// The one quiet line, if there is anything to say. Counts only: no folder or file is named.
    pub fn line(&self) -> Option<String> {
        let photos = |n: usize| if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
        let mut parts = Vec::new();
        if self.kept > 0 {
            parts.push(format!("{} kept their edits", photos(self.kept)));
        }
        if self.differing > 0 {
            parts.push(format!("{} have different edits in their other place", photos(self.differing)));
        }
        let text = parts.join("; ").replace("1 photo kept their", "1 photo kept its").replace("1 photo have different edits in their", "1 photo has different edits in its");
        (!text.is_empty()).then_some(text)
    }
}

/// Those the notice has not named before.
fn unsaid(cat: &Catalog, back: Vec<MovedBack>) -> Result<Vec<MovedBack>, String> {
    let mut out = Vec::new();
    for b in back {
        if cat.meta_get(&b.record).map_err(|e| format!("{e:#}"))?.is_none() {
            out.push(b);
        }
    }
    Ok(out)
}

/// The notice bar's words: one line per folder the photos are back in, and one naming no folder for those that may not be named.
fn notice_lines(cat: &Catalog, back: &[MovedBack]) -> Result<Vec<String>, String> {
    let mut folders: BTreeMap<Option<&str>, Vec<&MovedBack>> = BTreeMap::new();
    for b in back {
        folders.entry(b.named.then_some(b.folder.as_str())).or_default().push(b);
    }
    // the folder's name as the app shows it: a catalog path is lower case
    let names: BTreeMap<String, String> = cat.collections().map_err(|e| format!("{e:#}"))?.into_iter().map(|(path, name, ..)| (storylight_catalog::pathkey::canon(&path), name)).collect();
    let leaf = |dir: &str| names.get(dir).cloned().unwrap_or_else(|| storylight_ingest::location::leaf_of_text(dir));
    Ok(folders
        .into_iter()
        .map(|(folder, photos)| {
            let other = match folder.is_some() && photos.iter().all(|b| b.other == photos[0].other) {
                true => format!("in {}", leaf(&photos[0].other)),
                false => "somewhere else".into(),
            };
            let back_in = folder.map(|f| format!(" in {}", leaf(f))).unwrap_or_default();
            let n = photos.len();
            let (are, their, were) = if n == 1 { ("photo is", "its", "it was") } else { ("photos are", "their", "they were") };
            format!("{n} {are} back{back_in} with {their} older edits. Edits made while {were} {other} weren't brought back.")
        })
        .collect())
}

/// One pass at a time: two would each make the same stack.
static PASS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Carry what there is to carry. Reads and hashes on the caller's thread, which must be a worker; writes once. A failure is logged
/// and tried again at the next listing.
pub(crate) fn run(cat: &Catalog) -> Carried {
    let _one = PASS.lock().unwrap_or_else(|e| e.into_inner());
    let done = try_run(cat).unwrap_or_else(|e| {
        crate::applog::warn("catalog", &format!("edits of moved photos were not carried: {e}"));
        Carried::default()
    });
    if let Some(line) = done.line() {
        crate::applog::proc(&line);
    }
    for text in &done.back {
        crate::bus_bridge::publish("carry/back", serde_json::json!({ "id": SeqId::next().to_string(), "text": text }));
    }
    done
}

fn try_run(cat: &Catalog) -> Result<Carried, String> {
    let mut plan = cat.plan_carry(&|dir| crate::reach::is_offline(cat, dir)).map_err(|e| format!("{e:#}"))?;
    let mut done = Carried { kept: 0, differing: plan.differing, back: Vec::new() };
    plan.back = unsaid(cat, std::mem::take(&mut plan.back))?;
    if plan.is_empty() && plan.back.is_empty() {
        return Ok(done);
    }
    let back = notice_lines(cat, &plan.back)?;
    let mut ops = Vec::new();
    if !plan.items.is_empty() {
        ops.push(Op::CarryEdits { items: plan.items.clone(), keep_times: true });
    }
    ops.extend(plan.stacks.iter().map(|s| Op::SetStacks { collection: s.collection.clone(), stacks: vec![s.stack.clone()], remove: Vec::new(), ungroup: Vec::new() }));
    let kept = plan.items.len();
    let label = Carried { kept, ..Default::default() }.line().unwrap_or_else(|| "Stacks of moved photos".into());
    let msg = SeqId::next().to_string();
    let facts = crate::commands::record_change(cat, CARRY, &msg, history::LIBRARY, Actor::Algorithm, |tx| {
        if ops.is_empty() {
            tx.note_carried(&plan)?;
            return Ok((Vec::new(), None));
        }
        let (forward, inverse) = Op::batch(ops).apply_recorded(tx, &By { actor: Actor::Algorithm, seq: SeqId::next() })?;
        tx.note_carried(&plan)?;
        if inverse.is_empty() {
            return Ok((Vec::new(), None));
        }
        let facts = forward.facts(&inverse, tx)?;
        Ok((facts, Some(Recorded { forward, inverse, label })))
    })
    .map_err(|e| format!("{e:#}"))?;
    crate::commands::publish_facts(&facts, &msg, Actor::Algorithm, "update");
    (done.kept, done.back) = (kept, back);
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use storylight_catalog::{pathkey, TagEdit};
    use storylight_ingest::location::File;
    use storylight_ingest::MediaResource;

    struct Shoot {
        base: PathBuf,
        cat: Arc<Catalog>,
        /// `lib/Trip`
        trip: String,
    }

    impl Drop for Shoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn text(p: &Path) -> String {
        pathkey::canon_keep_case(&p.to_string_lossy())
    }

    fn file(dir: &str, name: &str) -> File {
        File::parse(&pathkey::canon(&pathkey::join(dir, name))).unwrap()
    }

    fn picture(at: &Path, n: u8) {
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * (n as u32 + 1)) as u8, (y * 3) as u8, n.wrapping_mul(40)])).save(at).unwrap();
    }

    /// A library of two listed folders, `lib` (with `Trip`, three made-up photos) and `other`, each photo's content key remembered.
    fn shoot(tag: &str) -> Shoot {
        let base = std::env::temp_dir().join(format!("sl-carry-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let trip = base.join("lib").join("Trip");
        std::fs::create_dir_all(&trip).unwrap();
        std::fs::create_dir_all(base.join("other")).unwrap();
        for (i, n) in ["a.jpg", "b.jpg", "c.jpg"].iter().enumerate() {
            picture(&trip.join(n), i as u8);
        }
        let cat = Arc::new(Catalog::open_at(&base.join("c.slcat"), None).unwrap().0);
        let mut s = cat.settings();
        s.folders = Some(vec![MediaResource::at(text(&base.join("lib"))), MediaResource::at(text(&base.join("other")))]);
        cat.save_settings(&s).unwrap();
        let trip = text(&trip);
        cat.collection_add(&trip, "Trip", "registered").unwrap();
        crate::library_cmds::scan_now(&cat, &trip, None).unwrap();
        for n in ["a.jpg", "b.jpg", "c.jpg"] {
            cat.content_key(&Path::new(&trip).join(n)).unwrap();
        }
        Shoot { base, cat, trip }
    }

    impl Shoot {
        fn dir(&self, under: &str) -> String {
            let d = self.base.join(under);
            std::fs::create_dir_all(&d).unwrap();
            text(&d)
        }

        /// As Windows would: the app is not told.
        fn move_to(&self, from: &str, to: &str, names: &[&str]) {
            for n in names {
                std::fs::rename(Path::new(from).join(n), Path::new(to).join(n)).unwrap();
            }
        }

        fn sync(&self) {
            let none = AtomicBool::new(false);
            crate::commands::sync::sync_and_carry(&self.cat, crate::commands::sync::sync_targets(&self.cat.settings()), &none, &mut |_, _| {}).unwrap();
        }

        /// One of everything a person can put on a photo.
        fn edit(&self, dir: &str, name: &str) {
            let f = file(dir, name);
            self.cat
                .transaction(|tx| {
                    tx.set_flag(&f, 1, Actor::User, SeqId::next())?;
                    tx.set_label(&f, Some(3))?;
                    tx.set_caption(&f, Some("made up"))?;
                    tx.set_score(&f, Some(310))?;
                    tx.set_tag_edit(&f, "bird", Some(TagEdit::Add))?;
                    tx.set_shortlisted(&f, true)
                })
                .unwrap();
            self.cat.develop_set(&pathkey::canon(&pathkey::join(dir, name)), "{\"exposure\":1.0}").unwrap();
        }

        fn has(&self, dir: &str, name: &str) -> String {
            let f = file(dir, name);
            let develop = self.cat.develop_get(&pathkey::canon(&pathkey::join(dir, name))).unwrap().map(|d| d.0).filter(|d| d != "{}"); // {} is an emptied edit
            self.cat
                .transaction(|tx| {
                    Ok(format!(
                        "flag={} label={:?} caption={:?} score={:?} tag={:?} shortlisted={} develop={develop:?}",
                        tx.flag_of(&f)?,
                        tx.label_of(&f)?,
                        tx.caption_of(&f)?,
                        tx.score_of(&f)?,
                        tx.tag_edit_of(&f, "bird")?,
                        tx.shortlisted(&f)?
                    ))
                })
                .unwrap()
        }

        fn flag(&self, dir: &str, name: &str) -> i8 {
            self.cat.transaction(|tx| tx.flag_of(&file(dir, name))).unwrap()
        }

        fn set_flag(&self, dir: &str, name: &str, flag: i8) {
            self.cat.set_flag(&file(dir, name), flag, Actor::User, SeqId::next()).unwrap();
        }

        fn step(&self, redo: bool) -> history::Outcome {
            history::step(&self.cat, history::LIBRARY, redo, Actor::User).unwrap()
        }
    }

    const NOTHING: &str = "flag=0 label=None caption=None score=None tag=None shortlisted=false develop=None";
    const ALL: [&str; 3] = ["a.jpg", "b.jpg", "c.jpg"];

    #[test]
    fn photos_moved_outside_the_app_keep_their_edits_and_the_old_rows_stay() {
        let s = shoot("moved");
        for n in ALL {
            s.edit(&s.trip, n);
        }
        let before: Vec<String> = ALL.iter().map(|n| s.has(&s.trip, n)).collect();
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &ALL);
        s.sync();
        for (n, was) in ALL.iter().zip(&before) {
            assert_eq!(&s.has(&scans, n), was, "{n} at the new place");
            assert_eq!(&s.has(&s.trip, n), was, "{n}: the old row is as it was");
        }
        assert_eq!(s.cat.images_of(&s.trip).unwrap().len(), 3, "no row is deleted");
    }

    /// #1174: a single photo's own name goes with it when it is moved outside the app, and Undo takes it back off.
    #[test]
    fn a_photo_moved_outside_the_app_keeps_its_own_name() {
        let s = shoot("ownname");
        let key = |dir: &str| format!("{}|*a.jpg", pathkey::canon(dir));
        s.cat.set_name("grouping", &key(&s.trip), Some("Monarch")).unwrap();
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.sync();
        let name = |dir: &str| s.cat.names("grouping").unwrap().get(&key(dir)).cloned();
        assert_eq!(name(&scans).as_deref(), Some("Monarch"), "at the new place");
        assert_eq!(name(&s.trip).as_deref(), Some("Monarch"), "the old one is as it was");
        s.step(false);
        assert_eq!(name(&scans), None, "undone");
        s.step(true);
        assert_eq!(name(&scans).as_deref(), Some("Monarch"), "redone");
    }

    /// The family scans (rule 5): the new place was found by an earlier Synchronize, the edits are carried by a later one.
    #[test]
    fn photos_already_found_in_the_new_place_are_carried_at_the_next_synchronize() {
        let s = shoot("found");
        s.edit(&s.trip, "a.jpg");
        let was = s.has(&s.trip, "a.jpg");
        let scans = s.dir("lib/Trip/Scans");
        std::fs::copy(Path::new(&s.trip).join("a.jpg"), Path::new(&scans).join("a.jpg")).unwrap();
        s.sync();
        assert_eq!(s.has(&scans, "a.jpg"), NOTHING, "two copies: nothing yet");
        std::fs::rename(Path::new(&s.trip).join("a.jpg"), s.base.join("set-aside.bin")).unwrap();
        s.sync();
        assert_eq!(s.has(&scans, "a.jpg"), was);
    }

    /// Each "do nothing" case moves `a.jpg` cleanly beside the doubtful `b.jpg`, so the case cannot pass by nothing being carried at all.
    fn only_a_is_carried(s: &Shoot, to: &str, b_name: &str) {
        assert_eq!(s.flag(to, "a.jpg"), 1, "the clean one is carried");
        assert_eq!(s.has(to, b_name), NOTHING, "the doubtful one is left alone");
    }

    #[test]
    fn two_copies_carry_nothing() {
        let s = shoot("copies");
        s.edit(&s.trip, "a.jpg");
        s.edit(&s.trip, "b.jpg");
        let (scans, second) = (s.dir("lib/Trip/Scans"), s.dir("lib/Second"));
        std::fs::copy(Path::new(&s.trip).join("b.jpg"), Path::new(&second).join("b.jpg")).unwrap();
        s.move_to(&s.trip, &scans, &["a.jpg", "b.jpg"]);
        s.sync();
        only_a_is_carried(&s, &scans, "b.jpg");
        assert_eq!(s.has(&second, "b.jpg"), NOTHING);
    }

    #[test]
    fn a_renamed_photo_carries_nothing() {
        let s = shoot("renamed");
        s.edit(&s.trip, "a.jpg");
        s.edit(&s.trip, "b.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        std::fs::rename(Path::new(&s.trip).join("b.jpg"), Path::new(&scans).join("b-renamed.jpg")).unwrap();
        s.sync();
        only_a_is_carried(&s, &scans, "b-renamed.jpg");
    }

    #[test]
    fn an_offline_folder_holding_the_same_file_carries_nothing() {
        let s = shoot("away");
        s.edit(&s.trip, "a.jpg");
        s.edit(&s.trip, "b.jpg");
        let backup = s.dir("other/Backup");
        std::fs::copy(Path::new(&s.trip).join("b.jpg"), Path::new(&backup).join("b.jpg")).unwrap();
        s.sync();
        s.cat.content_key(&Path::new(&backup).join("b.jpg")).unwrap();
        std::fs::rename(s.base.join("other"), s.base.join("unplugged")).unwrap();
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg", "b.jpg"]);
        s.sync();
        only_a_is_carried(&s, &scans, "b.jpg");
    }

    #[test]
    fn a_new_photo_already_edited_differently_is_not_overwritten() {
        let s = shoot("edited");
        s.edit(&s.trip, "a.jpg");
        s.edit(&s.trip, "b.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["b.jpg"]);
        // found by a scan before anything is carried, and rejected there by hand
        crate::library_cmds::scan_now(&s.cat, &scans, None).ok();
        s.cat.collection_add(&scans, "Scans", "registered").unwrap();
        crate::library_cmds::scan_now(&s.cat, &scans, None).unwrap();
        s.set_flag(&scans, "b.jpg", -1);
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.sync();
        assert_eq!(s.flag(&scans, "a.jpg"), 1, "the clean one is carried");
        assert_eq!(s.has(&scans, "b.jpg"), "flag=-1 label=None caption=None score=None tag=None shortlisted=false develop=None");
    }

    /// A sidecar that moved with the file says what the old row says: that is not a second opinion.
    #[test]
    fn a_new_photo_holding_only_the_same_values_gets_the_rest() {
        let s = shoot("same");
        s.edit(&s.trip, "a.jpg");
        let was = s.has(&s.trip, "a.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.cat.collection_add(&scans, "Scans", "registered").unwrap();
        crate::library_cmds::scan_now(&s.cat, &scans, None).unwrap();
        s.set_flag(&scans, "a.jpg", 1);
        s.sync();
        assert_eq!(s.has(&scans, "a.jpg"), was);
    }

    #[test]
    fn an_old_photo_with_no_remembered_key_carries_nothing() {
        let s = shoot("nokey");
        s.edit(&s.trip, "a.jpg");
        picture(&Path::new(&s.trip).join("d.jpg"), 3);
        crate::library_cmds::scan_now(&s.cat, &s.trip, None).unwrap();
        s.set_flag(&s.trip, "d.jpg", 1);
        let slot = format!("content_key:{}", pathkey::canon(&pathkey::join(&s.trip, "d.jpg")));
        s.cat.meta_take(&slot).unwrap();
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg", "d.jpg"]);
        s.sync();
        assert_eq!(s.flag(&scans, "a.jpg"), 1, "the clean one is carried");
        assert_eq!(s.flag(&scans, "d.jpg"), 0);
    }

    #[test]
    fn undo_takes_the_edits_back_and_a_synchronize_does_not_carry_them_again() {
        let s = shoot("undo");
        s.edit(&s.trip, "a.jpg");
        let was = s.has(&s.trip, "a.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.sync();
        assert_eq!(s.has(&scans, "a.jpg"), was);
        assert!(matches!(s.step(false), history::Outcome::Applied { .. }));
        assert_eq!(s.has(&scans, "a.jpg"), NOTHING);
        assert_eq!(s.has(&s.trip, "a.jpg"), was);
        s.sync();
        assert_eq!(s.has(&scans, "a.jpg"), NOTHING, "undone is not made again");
        assert!(matches!(s.step(true), history::Outcome::Applied { .. }));
        assert_eq!(s.has(&scans, "a.jpg"), was, "redo makes it");
    }

    /// Code Reviewer's condition (2): refused, and said.
    #[test]
    fn undo_after_the_new_photo_was_edited_is_refused_and_says_so() {
        let s = shoot("refused");
        s.edit(&s.trip, "a.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.sync();
        assert_eq!(s.flag(&scans, "a.jpg"), 1);
        s.set_flag(&scans, "a.jpg", -1);
        assert!(matches!(s.step(false), history::Outcome::Conflict { .. }));
        assert_eq!(s.flag(&scans, "a.jpg"), -1);
    }

    #[test]
    fn a_stack_that_moved_whole_is_made_again_and_one_that_moved_in_part_is_not() {
        let s = shoot("stacks");
        let all: Vec<String> = ALL.map(String::from).to_vec();
        crate::commands::stack::update_named(&s.cat, "m1", &s.trip, None, Some(&all), Actor::User, None).unwrap();
        let (part, whole) = (s.dir("lib/Part"), s.dir("lib/Whole"));
        s.set_flag(&s.trip, "a.jpg", 1);
        s.move_to(&s.trip, &part, &["a.jpg"]);
        s.sync();
        assert_eq!(s.flag(&part, "a.jpg"), 1);
        assert!(s.cat.stacks_of(&part).unwrap().is_empty(), "one of three: no stack");
        let two = shoot("stacks-whole");
        crate::commands::stack::update_named(&two.cat, "m1", &two.trip, None, Some(&all), Actor::User, None).unwrap();
        two.move_to(&two.trip, &two.dir("lib/Whole"), &ALL);
        two.sync();
        let made = two.cat.stacks_of(&two.dir("lib/Whole")).unwrap();
        assert_eq!(made.len(), 1, "{whole}");
        assert_eq!(made[0].files.len(), 3);
    }

    #[test]
    fn nothing_leaves_a_locked_folder_and_nothing_sensitive_goes_to_an_open_one() {
        for sensitive in [false, true] {
            let s = shoot(if sensitive { "sensitive" } else { "locked" });
            s.edit(&s.trip, "a.jpg");
            picture(&Path::new(&s.dir("lib/Plain")).join("d.jpg"), 3);
            s.sync();
            let plain = s.dir("lib/Plain");
            s.cat.content_key(&Path::new(&plain).join("d.jpg")).unwrap();
            s.set_flag(&plain, "d.jpg", 1);
            if sensitive {
                s.cat.set_collection_privacy(&s.trip, false, true).unwrap();
            } else {
                s.cat.set_collection_lock(&s.trip, Some("made-up-hash")).unwrap();
            }
            let open = s.dir("lib/Open");
            s.move_to(&s.trip, &open, &["a.jpg"]);
            s.move_to(&plain, &open, &["d.jpg"]);
            s.sync();
            assert_eq!(s.flag(&open, "d.jpg"), 1, "the clean one is carried");
            assert_eq!(s.has(&open, "a.jpg"), NOTHING, "sensitive={sensitive}");
        }
    }

    #[test]
    fn edits_made_while_a_photo_was_away_come_back_with_it() {
        let s = shoot("back");
        s.edit(&s.trip, "a.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.sync();
        assert_eq!(s.flag(&scans, "a.jpg"), 1);
        s.set_flag(&scans, "a.jpg", -1);
        s.move_to(&scans, &s.trip, &["a.jpg"]);
        s.sync();
        assert_eq!(s.flag(&s.trip, "a.jpg"), -1);
    }

    /// T1: a file of the same name that was never keyed. Online it is looked at; offline it blocks.
    #[test]
    fn an_unkeyed_file_of_the_same_name_blocks_only_when_it_could_be_the_same() {
        let s = shoot("unkeyed");
        s.edit(&s.trip, "a.jpg");
        s.edit(&s.trip, "b.jpg");
        let backup = s.dir("other/Backup");
        std::fs::copy(Path::new(&s.trip).join("a.jpg"), Path::new(&backup).join("a.jpg")).unwrap();
        picture(&Path::new(&s.dir("lib/Else")).join("b.jpg"), 7); // same name, another size
        s.sync();
        std::fs::rename(s.base.join("other"), s.base.join("unplugged")).unwrap();
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg", "b.jpg"]);
        s.sync();
        assert_eq!(s.flag(&scans, "b.jpg"), 1, "an online file of another size does not block");
        assert_eq!(s.has(&scans, "a.jpg"), NOTHING, "an offline one that could be it does");
    }

    struct Told;
    impl storylight_catalog::writer::DrainSink for Told {
        fn warn(&self, _: &str) {}
        fn unwritable(&self, _: usize, _: &[String]) {}
    }

    /// Write what is stale to the sidecars, as the app's writer does.
    fn drain(cat: &Catalog) {
        storylight_catalog::writer::drain(cat, &mut Default::default(), std::time::Instant::now(), None, &Told);
    }

    /// A made-up raw in `lib/Raw`, edited, with its sidecar written beside it. Returns the folder.
    fn raw(s: &Shoot) -> String {
        let mut settings = s.cat.settings();
        settings.store_lightroom_sidecars = true;
        s.cat.save_settings(&settings).unwrap();
        let dir = s.dir("lib/Raw");
        std::fs::write(Path::new(&dir).join("r.cr3"), b"a made-up raw").unwrap();
        s.sync();
        s.cat.content_key(&Path::new(&dir).join("r.cr3")).unwrap();
        s.edit(&dir, "r.cr3");
        drain(&s.cat);
        assert!(Path::new(&dir).join("r.xmp").is_file(), "the sidecar is there to move");
        dir
    }

    /// T4: the sidecar that moved with the raw brings flag, label and params; the score, tag correction and shortlist mark still come.
    #[test]
    fn a_raw_moved_with_its_sidecar_still_gets_what_the_sidecar_does_not_hold() {
        let s = shoot("sidecar");
        let from = raw(&s);
        let was = s.has(&from, "r.cr3");
        let to = s.dir("lib/RawMoved");
        s.move_to(&from, &to, &["r.cr3", "r.xmp"]);
        s.sync();
        s.cat.seed_dir_from_sidecars(Path::new(&to)).unwrap();
        s.sync();
        assert_eq!(s.has(&to, "r.cr3"), was);
    }

    /// T2: Lightroom changed the sidecar at the new place since our last write: it blocks, and it is not written over.
    #[test]
    fn a_sidecar_lightroom_changed_at_the_new_place_is_not_lost() {
        let s = shoot("lightroom");
        let from = raw(&s);
        let to = s.dir("lib/RawMoved");
        s.move_to(&from, &to, &["r.cr3", "r.xmp"]);
        let media = Path::new(&to).join("r.cr3");
        let theirs = storylight_catalog::xmp::SidecarState { flag: -1, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None };
        std::thread::sleep(std::time::Duration::from_millis(20));
        storylight_catalog::xmp::write_sidecar(&media, &theirs).unwrap();
        s.sync();
        drain(&s.cat);
        assert_eq!(storylight_catalog::xmp::read_sidecar(&media).unwrap().flag, Some(-1));
    }

    /// T2: the sidecar written for the copy does not bring it back after an undo.
    #[test]
    fn after_an_undo_a_sidecar_seed_does_not_bring_the_copy_back() {
        let s = shoot("reseed");
        let from = raw(&s);
        let to = s.dir("lib/RawMoved");
        s.move_to(&from, &to, &["r.cr3"]);
        s.sync();
        drain(&s.cat);
        assert_eq!(s.flag(&to, "r.cr3"), 1);
        assert!(matches!(s.step(false), history::Outcome::Applied { .. }));
        drain(&s.cat);
        s.cat.seed_dir_from_sidecars(Path::new(&to)).unwrap();
        s.sync();
        assert_eq!(s.has(&to, "r.cr3"), NOTHING);
    }

    /// The catalog forgets the old, hidden row, as a removal would.
    fn forget(s: &Shoot, dir: &str, name: &str) {
        s.cat
            .transaction(|tx| {
                let coll = tx.collection_row(dir)?;
                tx.remove_photos(coll, &[name.to_string()], false).map(|_| ())
            })
            .unwrap();
    }

    fn raster_of(s: &Shoot, dir: &str, name: &str) -> String {
        let params = s.cat.develop_get(&pathkey::canon(&pathkey::join(dir, name))).unwrap().expect("an edit").0;
        serde_json::from_str::<serde_json::Value>(&params).unwrap()["masks"][0]["components"][0]["raster"].as_str().expect("a raster").to_string()
    }

    #[test]
    fn a_carried_mask_outlives_the_old_row() {
        let s = shoot("mask");
        let id = "r0123456789abcdef0123";
        let row = s.cat.transaction(|_| Ok(())).map(|_| s.cat.photo_id_of(&file(&s.trip, "a.jpg")).unwrap().unwrap()).unwrap();
        s.cat.mask_raster_put(id, row, 2, 2, &[9, 8, 7, 6], "sky").unwrap();
        let edit = format!("{{\"masks\":[{{\"components\":[{{\"kind\":\"raster\",\"raster\":\"{id}\"}}]}}]}}");
        s.cat.develop_set(&pathkey::canon(&pathkey::join(&s.trip, "a.jpg")), &edit).unwrap();
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.sync();
        let mine = raster_of(&s, &scans, "a.jpg");
        assert_ne!(mine, id, "its own raster");
        forget(&s, &s.trip, "a.jpg");
        assert_eq!(s.cat.mask_raster_get(&mine).unwrap().expect("the mask still draws").alpha, [9, 8, 7, 6]);
        s.sync();
        assert!(matches!(s.step(false), history::Outcome::Applied { .. }), "the copy still counts as the same edit");
    }

    /// T1: nothing but the name, in a folder that cannot be looked at.
    #[test]
    fn an_offline_folder_with_a_file_of_the_same_name_carries_nothing() {
        let s = shoot("offline-name");
        s.edit(&s.trip, "a.jpg");
        s.edit(&s.trip, "b.jpg");
        picture(&Path::new(&s.dir("other/Backup")).join("b.jpg"), 7);
        s.sync();
        std::fs::rename(s.base.join("other"), s.base.join("unplugged")).unwrap();
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg", "b.jpg"]);
        s.sync();
        only_a_is_carried(&s, &scans, "b.jpg");
    }

    #[test]
    fn edits_on_both_sides_change_nothing_and_are_said() {
        let s = shoot("both");
        s.edit(&s.trip, "a.jpg");
        s.edit(&s.trip, "b.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg", "b.jpg"]);
        s.sync();
        for n in ["a.jpg", "b.jpg"] {
            s.set_flag(&s.trip, n, 2);
            s.set_flag(&scans, n, -1);
        }
        s.move_to(&scans, &s.trip, &["a.jpg", "b.jpg"]);
        let none = AtomicBool::new(false);
        let (_, carried) = crate::commands::sync::sync_and_carry(&s.cat, crate::commands::sync::sync_targets(&s.cat.settings()), &none, &mut |_, _| {}).unwrap();
        for n in ["a.jpg", "b.jpg"] {
            assert_eq!((s.flag(&s.trip, n), s.flag(&scans, n)), (2, -1), "{n}: neither side is written");
        }
        assert_eq!(carried.line().as_deref(), Some("2 photos have different edits in their other place"));
        assert_eq!(carried.back, ["2 photos are back in Trip with their older edits. Edits made while they were in Scans weren't brought back."]);
        assert_eq!(run(&s.cat).back, Vec::<String>::new(), "said once");
    }

    /// Rule 5: the new place was found before this shipped; opening the old folder is enough.
    #[test]
    fn opening_the_old_folder_carries_to_photos_already_found() {
        let s = shoot("opened");
        s.edit(&s.trip, "a.jpg");
        let was = s.has(&s.trip, "a.jpg");
        let scans = s.dir("lib/Trip/Scans");
        std::fs::copy(Path::new(&s.trip).join("a.jpg"), Path::new(&scans).join("a.jpg")).unwrap();
        s.sync();
        std::fs::rename(Path::new(&s.trip).join("a.jpg"), s.base.join("set-aside.bin")).unwrap();
        assert_eq!(s.has(&scans, "a.jpg"), NOTHING);
        let (grouped, carrying) = crate::stacking::completed_and_carry(s.cat.clone(), &s.trip);
        assert!(grouped.is_some(), "the folder counts as grouped");
        tauri::async_runtime::block_on(carrying.expect("a pass")).unwrap();
        assert_eq!(s.has(&scans, "a.jpg"), was);
    }

    /// What an undone carry leaves (an empty edit, an empty caption, a cleared label) is nothing (Tech Lead): not "edited", still
    /// untouched for Auto on import, and no block when there is something to carry.
    #[test]
    fn emptied_values_count_as_nothing() {
        let s = shoot("emptied");
        s.edit(&s.trip, "a.jpg");
        let was = s.has(&s.trip, "a.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.sync();
        assert!(matches!(s.step(false), history::Outcome::Applied { .. }));
        let new = pathkey::canon(&pathkey::join(&scans, "a.jpg"));
        let params = s.cat.develop_get(&new).unwrap().expect("the undo leaves an empty edit").0;
        assert_eq!(params, "{}");
        assert!(!crate::commands::develop::is_edited(&params, false), "no edited mark");
        assert!(crate::commands::develop::as_shown(&params, false).1.is_empty(), "nothing changed, to a reader");
        assert!(!crate::commands::auto::has_stored_edit(&s.cat, &new), "Auto on import may");
        // forget that it was copied: the empties alone must not be in the way
        let old = pathkey::canon(&pathkey::join(&s.trip, "a.jpg"));
        let (x, y) = if old < new { (&old, &new) } else { (&new, &old) };
        s.cat.meta_set(&format!("carried:{x}|{y}"), "").unwrap();
        s.sync();
        assert_eq!(s.has(&scans, "a.jpg"), was);
    }

    /// Edits on both sides of a move back, where one folder is Locked or Sensitive: still said, with no folder named (Code Reviewer).
    fn moved_back_from_scans(tag: &str, shut: impl Fn(&Shoot, &str)) -> Vec<String> {
        let s = shoot(tag);
        s.edit(&s.trip, "a.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.sync();
        s.set_flag(&s.trip, "a.jpg", 2);
        s.set_flag(&scans, "a.jpg", -1);
        shut(&s, &scans);
        s.move_to(&scans, &s.trip, &["a.jpg"]);
        let none = AtomicBool::new(false);
        let (_, carried) = crate::commands::sync::sync_and_carry(&s.cat, crate::commands::sync::sync_targets(&s.cat.settings()), &none, &mut |_, _| {}).unwrap();
        assert_eq!((s.flag(&s.trip, "a.jpg"), s.flag(&scans, "a.jpg")), (2, -1), "nothing is written");
        carried.back
    }

    const UNNAMED: &str = "1 photo is back with its older edits. Edits made while it was somewhere else weren't brought back.";

    #[test]
    fn back_from_a_locked_folder_is_said_without_names() {
        let back = moved_back_from_scans("back-locked", |s, scans| {
            s.cat.set_collection_lock(scans, Some("made-up-hash")).unwrap();
        });
        assert_eq!(back, [UNNAMED]);
    }

    /// Newer edits made in a Locked folder stay there (nothing leaves a lock), and that is said too.
    #[test]
    fn newer_edits_left_in_a_locked_folder_are_said() {
        let s = shoot("left-locked");
        s.edit(&s.trip, "a.jpg");
        let scans = s.dir("lib/Trip/Scans");
        s.move_to(&s.trip, &scans, &["a.jpg"]);
        s.sync();
        s.set_flag(&scans, "a.jpg", -1);
        s.cat.set_collection_lock(&scans, Some("made-up-hash")).unwrap();
        let was = s.flag(&s.trip, "a.jpg");
        s.move_to(&scans, &s.trip, &["a.jpg"]);
        let none = AtomicBool::new(false);
        let (_, carried) = crate::commands::sync::sync_and_carry(&s.cat, crate::commands::sync::sync_targets(&s.cat.settings()), &none, &mut |_, _| {}).unwrap();
        assert_eq!(s.flag(&s.trip, "a.jpg"), was, "nothing leaves the lock");
        assert_eq!(carried.back, [UNNAMED]);
    }

    #[test]
    fn back_to_a_sensitive_folder_is_said_without_names() {
        let back = moved_back_from_scans("back-sensitive", |s, _| {
            s.cat.set_collection_privacy(&s.trip, false, true).unwrap();
        });
        assert_eq!(back, [UNNAMED]);
    }

    /// Code Reviewer's condition (3): one pass on a made-up catalog of 60,000 rows with 200 missing photos. Run by hand.
    #[test]
    #[ignore = "a timing, not a check"]
    fn time_one_pass_over_a_large_catalog() {
        let base = std::env::temp_dir().join(format!("sl-carry-time-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let db = base.join("c.slcat");
        let cat = Catalog::open_at(&db, None).unwrap().0;
        let dir = |n: &str| {
            let d = base.join("lib").join(n);
            std::fs::create_dir_all(&d).unwrap();
            text(&d)
        };
        let mut rows: Vec<(String, String, String)> = Vec::new(); // folder, name, content key
        for i in 0..59_600 {
            rows.push((dir(&format!("f{}", i / 200)), format!("s{i}.jpg"), format!("100-{i:x}")));
        }
        let olds: Vec<String> = (0..4).map(|k| dir(&format!("old{k}"))).collect();
        let new = dir("new");
        for i in 0..200 {
            let (name, key) = (format!("m{i}.jpg"), format!("5-m{i:x}"));
            rows.push((olds[i % 4].clone(), name.clone(), key.clone()));
            std::fs::write(Path::new(&new).join(&name), b"12345").unwrap();
            rows.push((new.clone(), name, key));
        }
        let folders: std::collections::BTreeSet<&String> = rows.iter().map(|r| &r.0).collect();
        for f in &folders {
            cat.collection_add(f, "made up", "registered").unwrap();
        }
        cat.transaction(|tx| {
            for (d, n, _) in &rows {
                tx.set_flag(&file(d, n), if olds.contains(d) { 1 } else { 0 }, Actor::User, SeqId::next())?;
            }
            Ok(())
        })
        .unwrap();
        for (d, n, k) in &rows {
            cat.meta_set(&format!("content_key:{}", pathkey::canon(&pathkey::join(d, n))), &format!("0:5:{k}")).unwrap();
        }
        for d in &olds {
            cat.note_listing(d, std::iter::empty::<&str>()).unwrap();
        }
        drop(cat);
        let cat = Catalog::open_at(&db, None).unwrap().0;
        for round in ["first pass, plans and writes 200", "second pass, nothing to write", "third pass"] {
            let t = std::time::Instant::now();
            let plan = cat.plan_carry(&|d| crate::reach::is_offline(&cat, d)).unwrap();
            let planned = t.elapsed();
            let t = std::time::Instant::now();
            let done = run(&cat);
            println!("{round}: plan {planned:?} ({} to write), run {:?} (kept {})", plan.items.len(), t.elapsed(), done.kept);
        }
        drop(cat);
        let _ = std::fs::remove_dir_all(&base);
    }
}

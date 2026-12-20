//! This computer: a folder on a disk. File by file: each file goes in as it is sent, so a cancel keeps what was already written (as the Export always
//! has). A name already taken is never overwritten: the next free `<stem>-2.<ext>`, `-3`, ... is used (the file system decides what "taken" means, so
//! `IMG_1.JPG` counts as `IMG_1.jpg` on NTFS), and a write that fails leaves no half file behind.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::{fingerprint_extend, now_ms, Batch, Destination, Error, File, Finished, Folder, Item, Receipt, Rules};

/// A folder on this computer.
pub struct Local {
    folder: Folder,
}

impl Local {
    pub fn new(folder: &Folder) -> Local {
        Local { folder: folder.clone() }
    }
}

impl Destination for Local {
    fn id(&self) -> &'static str {
        "local"
    }

    fn rules(&self) -> Rules {
        Rules { formats: Vec::new(), max_bytes: None, needs_caption: false }
    }

    fn start(&self) -> Result<Box<dyn Batch>, Error> {
        let dir = self.folder.local_path().map_err(|e| Error(e.to_string()))?;
        if !dir.is_dir() {
            return Err(Error(format!("The folder {} is not there.", self.folder)));
        }
        Ok(Box::new(LocalBatch { dir, folder: self.folder.clone(), sent: Vec::new() }))
    }
}

struct LocalBatch {
    dir: PathBuf,
    folder: Folder,
    sent: Vec<Receipt>,
}

impl Batch for LocalBatch {
    fn add(&mut self, staged: &File, item: &Item) -> Result<Receipt, Error> {
        let src = staged.local_path().map_err(|e| Error(e.to_string()))?;
        let mut reader = std::fs::File::open(&src).map_err(|e| Error(format!("could not read the staged file: {e}")))?;
        let ext = staged.extension().unwrap_or("");
        let (name, bytes, fingerprint) = copy_new(&self.dir, &item.stem, ext, &mut reader)?;
        let mut location = self.folder.file(&name);
        if let Some(kind) = staged.kind() {
            location = location.with_kind(kind);
        }
        let receipt = Receipt { photo: item.photo.clone(), destination: "local", location, bytes, fingerprint, at_ms: now_ms() };
        self.sent.push(receipt.clone());
        Ok(receipt)
    }

    fn finish(self: Box<Self>) -> Finished {
        let mut receipts = Vec::new();
        let mut problems = Vec::new();
        for r in self.sent {
            let there = r.location.local_path().ok().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len());
            match there {
                Some(n) if n == r.bytes => receipts.push(r),
                Some(n) => problems.push((r.photo.clone(), format!("{} is {n} bytes, not the {} that were written", r.location, r.bytes))),
                None => problems.push((r.photo.clone(), format!("{} is not there after it was written", r.location))),
            }
        }
        Finished { receipts, problems, all_or_nothing: false }
    }

    fn abandon(self: Box<Self>) {
        // file by file: what was written stays, exactly as a cancelled Export has always left it
    }
}

/// Write what `reader` gives as `<stem>.<ext>` in `dir` without replacing anything, and say which name it got, how many bytes, and their fingerprint.
/// A failure part way removes the half file.
pub(crate) fn copy_new(dir: &Path, stem: &str, ext: &str, reader: &mut dyn Read) -> Result<(String, u64, u64), Error> {
    for n in 1u32.. {
        let name = match (n, ext.is_empty()) {
            (1, false) => format!("{stem}.{ext}"),
            (1, true) => stem.to_string(),
            (_, false) => format!("{stem}-{n}.{ext}"),
            (_, true) => format!("{stem}-{n}"),
        };
        let dest = dir.join(&name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&dest) {
            Ok(mut f) => {
                let done = (|| -> std::io::Result<(u64, u64)> {
                    let (mut total, mut h) = (0u64, 0xcbf29ce484222325u64);
                    let mut buf = vec![0u8; 256 * 1024];
                    loop {
                        let n = reader.read(&mut buf)?;
                        if n == 0 {
                            break;
                        }
                        f.write_all(&buf[..n])?;
                        h = fingerprint_extend(h, &buf[..n]);
                        total += n as u64;
                    }
                    f.flush()?;
                    Ok((total, h))
                })();
                return match done {
                    Ok((bytes, h)) => Ok((name, bytes, h)),
                    Err(e) => {
                        drop(f);
                        let _ = std::fs::remove_file(&dest);
                        Err(Error(format!("could not write the file: {e}")))
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Error(format!("could not write the file: {e}"))),
        }
    }
    unreachable!("the loop only ends by returning")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fingerprint, Staging};

    fn dirs(name: &str) -> (PathBuf, Folder, Folder, PathBuf) {
        let p = std::env::temp_dir().join(format!("sl-local-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("out")).unwrap();
        std::fs::create_dir_all(p.join("stage")).unwrap();
        let out = Folder::parse(&p.join("out").to_string_lossy()).unwrap();
        let stage = Folder::parse(&p.join("stage").to_string_lossy()).unwrap();
        let out_dir = p.join("out");
        (p, out, stage, out_dir)
    }

    fn item(photo: &str) -> Item {
        Item { photo: photo.into(), stem: "IMG_0001".into() }
    }

    #[test]
    fn files_go_in_by_name_and_a_taken_name_gets_the_next_free_one() {
        let (p, out, stage, out_dir) = dirs("names");
        std::fs::write(out_dir.join("IMG_0001.jpg"), b"somebody's own file").unwrap();
        let mut s = Staging::new(&stage, 1).unwrap();
        let mut batch = Local::new(&out).start().unwrap();
        let mut names = Vec::new();
        for (i, bytes) in [b"one".as_slice(), b"two", b"three"].into_iter().enumerate() {
            let f = s.stage("jpg", "image/jpeg", bytes).unwrap();
            let r = batch.add(&f, &item(&format!("photo{i}"))).unwrap();
            assert_eq!((r.bytes, r.fingerprint), (bytes.len() as u64, fingerprint(bytes)));
            assert_eq!((r.destination, r.location.kind()), ("local", Some("image/jpeg")));
            names.push(r.location.name().to_string());
        }
        assert_eq!(names, ["IMG_0001-2.jpg", "IMG_0001-3.jpg", "IMG_0001-4.jpg"]);
        assert_eq!(std::fs::read(out_dir.join("IMG_0001.jpg")).unwrap(), b"somebody's own file", "a file that was there is never touched");
        let done = batch.finish();
        assert_eq!((done.receipts.len(), done.problems.len(), done.all_or_nothing), (3, 0, false));
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn a_failed_write_leaves_no_half_file_and_a_missing_staged_file_leaves_nothing() {
        struct Dies(usize);
        impl Read for Dies {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::Error::other("the source went away"));
                }
                self.0 -= 1;
                buf[0] = 7;
                Ok(1)
            }
        }
        let (p, out, _stage, out_dir) = dirs("half");
        let err = copy_new(&out_dir, "IMG_0001", "jpg", &mut Dies(5)).unwrap_err();
        assert!(err.0.contains("the source went away"), "{err}");
        assert_eq!(std::fs::read_dir(&out_dir).unwrap().count(), 0, "no half file");
        let mut batch = Local::new(&out).start().unwrap();
        let gone = out.file("not-staged.jpg");
        assert!(batch.add(&gone, &item("x")).is_err());
        assert_eq!(std::fs::read_dir(&out_dir).unwrap().count(), 0, "nothing was made");
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn a_cancelled_batch_keeps_what_was_written_and_a_file_that_changed_is_a_problem() {
        let (p, out, stage, out_dir) = dirs("cancel");
        let mut s = Staging::new(&stage, 2).unwrap();
        let mut batch = Local::new(&out).start().unwrap();
        let r = batch.add(&s.stage("jpg", "image/jpeg", b"kept").unwrap(), &item("a")).unwrap();
        batch.abandon();
        assert_eq!(std::fs::read(r.location.local_path().unwrap()).unwrap(), b"kept");
        let mut batch = Local::new(&out).start().unwrap();
        let r = batch.add(&s.stage("jpg", "image/jpeg", b"twelve bytes").unwrap(), &item("b")).unwrap();
        std::fs::write(r.location.local_path().unwrap(), b"cut").unwrap();
        let done = batch.finish();
        assert_eq!((done.receipts.len(), done.problems.len()), (0, 1));
        assert!(done.problems[0].1.contains("3 bytes"), "{:?}", done.problems);
        let _ = std::fs::remove_dir_all(&p);
        let _ = out_dir;
    }

    #[test]
    fn it_takes_any_format_and_refuses_a_folder_that_is_not_there() {
        let rules = Local::new(&Folder::parse(&std::env::temp_dir().to_string_lossy()).unwrap()).rules();
        assert_eq!((rules.formats.len(), rules.max_bytes, rules.needs_caption), (0, None, false));
        let missing = Folder::parse(&std::env::temp_dir().join("sl-local-no-such-folder").to_string_lossy()).unwrap();
        let err = Local::new(&missing).start().err().expect("refused");
        assert!(err.0.contains("is not there"), "{err}");
    }
}

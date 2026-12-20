//! Exports and where they go (#1071; docs/design/files-and-folders.md, Part B).
//!
//! An export is four steps, and only the middle two belong to a destination:
//!
//! 1. **Render** (the app's renderer, which knows nothing of destinations): the finished bytes of one photo, staged as a [`File`] in the
//!    [`Staging`] area.
//! 2. **Send** ([`Batch::add`]): each staged file goes into a batch. This computer copies it into a folder; S3 would upload it; GitHub would add a
//!    blob to a tree; Instagram would make a child container.
//! 3. **Finish** ([`Batch::finish`]): this computer spot-checks what it wrote; S3 would compare the checksum it was given; GitHub would make ONE
//!    commit for the batch; Instagram would publish the post.
//! 4. **Tidy** (shared, outside the destinations): the staged files are deleted. [`Staging`] does it when it is dropped, so it runs on a finish, a
//!    cancel, a failure and a panic alike, and [`Staging::sweep`] removes what a crash left behind.
//!
//! The interface is one verb, not CRUD: `start` a batch, `add` files, `finish`. A [`Receipt`] says what was sent where and when; the app keeps the
//! receipts in the catalog. A destination says whether its batch is all or nothing ([`Finished::all_or_nothing`]) so a failure can be reported
//! honestly: "nothing was published" or "12 of 37 were copied".
//!
//! Built now: `local` (feature `local`, on by default). Sketched only, not built, with no code and no feature:
//! - `s3`: a bucket and a key prefix; likely one API over many stores (OpenDAL); the receipt carries the key and the web address; file by file.
//! - `github`: a repository, a branch and a path; a write is a COMMIT, so the batch is all or nothing (Git Data API: blobs, tree, commit, move the
//!   branch, no local clone).
//! - `instagram`: an account; a POST, not a file, so a batch of up to 10 is one carousel; all or nothing. Its API has wanted a public address for the
//!   photos rather than raw bytes: check the current documentation when it is built.
//!
//! Credentials never live in a [`File`], a destination or the catalog: they stay in the operating system's credential store, and the person signs in.
//!
//! Every write to a disk in this crate is in `local` or `staging` (a source scan in this file keeps it so), so a later destination cannot bypass the batch.

use std::fmt;

pub use storylight_ingest::location::{File, Folder};

mod staging;
pub use staging::Staging;

#[cfg(feature = "local")]
pub mod local;

/// Why a step failed, in words a person can read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error(e.to_string())
    }
}

/// What a destination accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    /// The MIME types it takes; empty means any.
    pub formats: Vec<&'static str>,
    /// The biggest file it takes, in bytes, or no limit.
    pub max_bytes: Option<u64>,
    /// Whether every item must come with a caption (Instagram).
    pub needs_caption: bool,
}

/// One photo's part of a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The photo's catalog key (the path it came from).
    pub photo: String,
    /// The name wanted, without its extension (`IMG_0001`). A destination that already holds the name chooses the next free one.
    pub stem: String,
}

/// What was sent where, and when: the app turns it into a catalog row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub photo: String,
    /// The destination's short name (`local`).
    pub destination: &'static str,
    /// Where it ended up. On this computer the new file's location.
    pub location: File,
    pub bytes: u64,
    /// FNV-1a over the bytes (see [`fingerprint`]).
    pub fingerprint: u64,
    /// When it was sent, milliseconds since 1970.
    pub at_ms: i64,
}

/// What a batch came to, once finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// Everything that went and was checked.
    pub receipts: Vec<Receipt>,
    /// What went but did not pass the check at the end (a file that is not the size that was sent), by photo, with why.
    pub problems: Vec<(String, String)>,
    /// Whether the destination makes the whole batch or none of it (GitHub, Instagram), or file by file (this computer, S3).
    pub all_or_nothing: bool,
}

/// A place exports can go.
pub trait Destination: Send + Sync {
    /// The short name receipts carry (`local`).
    fn id(&self) -> &'static str;
    /// What it accepts.
    fn rules(&self) -> Rules;
    /// Begin a batch. Nothing is sent yet.
    fn start(&self) -> Result<Box<dyn Batch>, Error>;
}

/// A batch of files on their way to a destination.
pub trait Batch: Send {
    /// Send one staged file. An `Err` is this item's failure: the batch carries on with the next (a destination that is all or nothing says so in
    /// [`Finished`] and the caller abandons the batch instead).
    fn add(&mut self, staged: &File, item: &Item) -> Result<Receipt, Error>;
    /// End the batch: the spot-check, the commit, the post.
    fn finish(self: Box<Self>) -> Finished;
    /// Give the batch up without finishing it. What a file-by-file destination already wrote stays; an all-or-nothing one sends nothing.
    fn abandon(self: Box<Self>);
}

/// FNV-1a over `bytes`: a stable fingerprint (no dependency; the same on every machine, and what the export pins use).
pub fn fingerprint(bytes: &[u8]) -> u64 {
    fingerprint_extend(0xcbf29ce484222325, bytes)
}

/// [`fingerprint`] carried on over more bytes: `fingerprint_extend(fingerprint(a), b) == fingerprint(a ++ b)`.
pub fn fingerprint_extend(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h = (h ^ *b as u64).wrapping_mul(0x100000001b3);
    }
    h
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fingerprint_carries_on_over_more_bytes() {
        let (a, b) = (b"hello ".as_slice(), b"world".as_slice());
        assert_eq!(fingerprint_extend(fingerprint(a), b), fingerprint(b"hello world"));
        assert_eq!(fingerprint(b""), 0xcbf29ce484222325);
        assert_eq!(fingerprint(b"a"), 0xaf63dc4c8601ec8c, "the published FNV-1a 64 of \"a\"");
    }

    /// Every write to a disk is in `local` or `staging`: a destination added later cannot reach around the batch.
    #[test]
    fn no_file_is_written_or_removed_outside_local_and_staging() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let banned = ["fs::write", "File::create", "OpenOptions", "remove_file", "remove_dir", "fs::rename", "fs::copy", "create_dir"];
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == "local.rs" || name == "staging.rs" || !name.ends_with(".rs") {
                continue;
            }
            let text = std::fs::read_to_string(e.path()).unwrap();
            let code = text.split("\n#[cfg(test)]").next().unwrap();
            for (i, line) in code.lines().enumerate() {
                let t = line.trim_start();
                if t.starts_with("//") {
                    continue;
                }
                for b in banned {
                    assert!(!t.contains(b), "{name}:{} writes to a disk outside local and staging: {t}", i + 1);
                }
            }
        }
    }
}

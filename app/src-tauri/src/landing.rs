//! How an import tells the rest of the app which files have landed (#559,
//! docs/design/import-flow.md section 3.2).
//!
//! Each file the copy publishes is collected into a batch. A batch is written
//! to the catalog in ONE transaction (`photo_add`) and then announced as ONE
//! `photo.added` fact, after the commit, so a fast card raises at most four
//! transactions and four facts a second, not one of each per file, and a flag
//! pressed meanwhile never queues behind a run of single-row writes on the one
//! writer. Time is passed in, so a test needs no sleeping.
//!
//! This is the same rule `CatalogSink` of per-photo-scheduling.md names (one
//! transaction per batch, publish after commit), in its own module: that sink is
//! not built yet (#45 B5) and can take this over.

use std::time::{Duration, Instant};

use storylight_ingest::Landed;

/// A batch is written and announced at most this often.
pub const BATCH_EVERY: Duration = Duration::from_millis(250);

/// Where a batch goes.
pub trait Sink {
    /// All of the batch's rows `(path, mtime)`, in one transaction.
    fn commit(&mut self, rows: &[(String, i64)]) -> Result<(), String>;
    /// Called once per batch, only after `commit` succeeded.
    fn announce(&mut self, collection: &str, rows: &[(String, i64)]);
}

/// The real sink: the catalog, then the bus.
pub struct CatalogSink(pub std::sync::Arc<storylight_catalog::Catalog>);

impl Sink for CatalogSink {
    fn commit(&mut self, rows: &[(String, i64)]) -> Result<(), String> {
        self.0.photo_add(rows).map_err(|e| e.to_string())
    }

    fn announce(&mut self, collection: &str, rows: &[(String, i64)]) {
        crate::bus_bridge::publish("photo.added", added_payload(collection, rows));
    }
}

/// The `photo.added` fact. `paths` are spelled as the Library scan spells a frame's path (forward slashes, the file's own case), so the screen takes them
/// for the same files; `leaves` are their file names, one for each, so the page never splits a path to show one (#1070 A3).
pub fn added_payload(collection: &str, rows: &[(String, i64)]) -> serde_json::Value {
    let paths: Vec<String> = rows.iter().map(|(p, _)| storylight_ingest::pathkey::from_path(std::path::Path::new(p))).collect();
    let leaves: Vec<String> = paths.iter().map(|p| storylight_ingest::place::Place::file_text(p).map(|pl| pl.leaf).unwrap_or_else(|| p.clone())).collect();
    serde_json::json!({
        "collection": collection,
        "paths": paths,
        "leaves": leaves,
        "mtimes": rows.iter().map(|(_, t)| *t).collect::<Vec<_>>(),
    })
}

/// A sink that hands each committed batch's paths on, after the commit and the announcement: the
/// analysis of the photos that have landed (#226) starts from here, not from the end of the copy.
pub struct AndThen<S: Sink, F: FnMut(&[String])>(pub S, pub F);

impl<S: Sink, F: FnMut(&[String])> Sink for AndThen<S, F> {
    fn commit(&mut self, rows: &[(String, i64)]) -> Result<(), String> {
        self.0.commit(rows)
    }

    fn announce(&mut self, collection: &str, rows: &[(String, i64)]) {
        self.0.announce(collection, rows);
        let paths: Vec<String> = rows.iter().map(|(p, _)| p.clone()).collect();
        (self.1)(&paths);
    }
}

pub struct Batcher<S: Sink> {
    sink: S,
    collection: String,
    pending: Vec<(String, i64)>,
    last: Instant,
    every: Duration,
}

impl<S: Sink> Batcher<S> {
    /// `now` starts the first batch's clock.
    pub fn new(sink: S, collection: &str, every: Duration, now: Instant) -> Self {
        Self { sink, collection: collection.to_string(), pending: Vec::new(), last: now, every }
    }

    /// A file has landed. Its row is the file's mtime, which the Library scan would
    /// use for the capture time until the EXIF pass finds the real one.
    pub fn landed(&mut self, file: Landed, now: Instant) {
        let mtime = file.mtime.unwrap_or_else(unix_now);
        self.pending.push((file.path, mtime));
        self.tick(now);
    }

    /// Write and announce the batch if it is due.
    pub fn tick(&mut self, now: Instant) {
        if !self.pending.is_empty() && now.duration_since(self.last) >= self.every {
            self.flush(now);
        }
    }

    /// Write and announce whatever is waiting (the end of the import).
    pub fn flush(&mut self, now: Instant) {
        if self.pending.is_empty() {
            return;
        }
        let rows = std::mem::take(&mut self.pending);
        self.last = now;
        match self.sink.commit(&rows) {
            Ok(()) => self.sink.announce(&self.collection, &rows),
            // Only logged: if the final flush fails nothing retries it, and those rows wait
            // for the next scan of the collection.
            Err(e) => {
                crate::applog::warn("proc", &format!("import: could not record {} landed photo(s): {e}", rows.len()));
                // Not announced (nothing was committed): they go out with the next batch.
                let newer = std::mem::replace(&mut self.pending, rows);
                self.pending.extend(newer);
            }
        }
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records what happened, in order.
    #[derive(Default)]
    struct Log {
        events: Vec<String>,
        fail_next: bool,
    }

    struct Fake<'a>(&'a std::cell::RefCell<Log>);

    impl Sink for Fake<'_> {
        fn commit(&mut self, rows: &[(String, i64)]) -> Result<(), String> {
            let mut l = self.0.borrow_mut();
            if std::mem::take(&mut l.fail_next) {
                l.events.push(format!("commit failed ({})", rows.len()));
                return Err("busy".into());
            }
            l.events.push(format!("commit {}", rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>().join(",")));
            Ok(())
        }
        fn announce(&mut self, collection: &str, rows: &[(String, i64)]) {
            self.0.borrow_mut().events.push(format!("announce {collection} {}", rows.len()));
        }
    }

    /// #1070 A3: the fact carries each file's name beside its path, in the same order, so the page shows a name without splitting a path.
    #[test]
    fn the_added_fact_names_each_file() {
        let rows = vec![("D:\\Shoots\\A\\IMG_1.CR3".to_string(), 5), ("D:\\Shoots\\A\\IMG_2.CR3".to_string(), 6)];
        let v = added_payload("d:/shoots/a", &rows);
        assert_eq!(v["leaves"], serde_json::json!(["IMG_1.CR3", "IMG_2.CR3"]), "{v}");
        assert_eq!(v["paths"].as_array().unwrap().len(), 2);
        assert_eq!(v["mtimes"], serde_json::json!([5, 6]));
    }

    fn file(n: &str, t: i64) -> Landed {
        Landed { path: n.to_string(), mtime: Some(t) }
    }

    fn ms(base: Instant, n: u64) -> Instant {
        base + Duration::from_millis(n)
    }

    /// Three files in 100 ms are one transaction and one fact, the fact after the
    /// commit, and the files in the order they landed.
    #[test]
    fn files_in_one_quarter_second_are_one_transaction_and_one_fact_after_the_commit() {
        let log = std::cell::RefCell::new(Log::default());
        let t0 = Instant::now();
        let mut b = Batcher::new(Fake(&log), "E:/zoo", BATCH_EVERY, t0);
        b.landed(file("a", 1), ms(t0, 10));
        b.landed(file("b", 2), ms(t0, 60));
        b.landed(file("c", 3), ms(t0, 100));
        assert!(log.borrow().events.is_empty(), "nothing is written inside the quarter second");
        b.flush(ms(t0, 120)); // the import ended
        assert_eq!(log.borrow().events, vec!["commit a,b,c", "announce E:/zoo 3"], "one transaction, then one fact");
    }

    #[test]
    fn a_file_after_the_quarter_second_flushes_the_batch_with_it_in_it() {
        let log = std::cell::RefCell::new(Log::default());
        let t0 = Instant::now();
        let mut b = Batcher::new(Fake(&log), "E:/zoo", BATCH_EVERY, t0);
        b.landed(file("a", 1), ms(t0, 10));
        b.landed(file("b", 2), ms(t0, 300));
        assert_eq!(log.borrow().events, vec!["commit a,b", "announce E:/zoo 2"]);
        // The clock restarts at the flush: the next file waits for its own quarter second.
        b.landed(file("c", 3), ms(t0, 400));
        assert_eq!(log.borrow().events.len(), 2);
        b.tick(ms(t0, 560)); // the next file starts copying (progress ticks the batcher)
        assert_eq!(log.borrow().events[2..], ["commit c", "announce E:/zoo 1"]);
    }

    #[test]
    fn a_failed_commit_announces_nothing_and_the_rows_go_out_with_the_next_batch() {
        let log = std::cell::RefCell::new(Log { fail_next: true, ..Default::default() });
        let t0 = Instant::now();
        let mut b = Batcher::new(Fake(&log), "E:/zoo", BATCH_EVERY, t0);
        b.landed(file("a", 1), ms(t0, 300));
        assert_eq!(log.borrow().events, vec!["commit failed (1)"], "no fact for rows that were not written");
        b.landed(file("b", 2), ms(t0, 900));
        assert_eq!(log.borrow().events[1..], ["commit a,b", "announce E:/zoo 2"], "the retry keeps the order");
    }

    /// #226: the paths of a batch go on to the analysis only once the rows are committed, and not at all
    /// for a batch that failed to commit.
    #[test]
    fn a_batch_is_handed_to_the_analysis_only_after_its_commit() {
        let log = std::cell::RefCell::new(Log { fail_next: true, ..Default::default() });
        let handed = std::cell::RefCell::new(Vec::<String>::new());
        let t0 = Instant::now();
        let mut b = Batcher::new(AndThen(Fake(&log), |p: &[String]| handed.borrow_mut().push(p.join(","))), "E:/zoo", BATCH_EVERY, t0);
        b.landed(file("a", 1), ms(t0, 300));
        assert!(handed.borrow().is_empty(), "nothing committed, nothing queued");
        b.landed(file("b", 2), ms(t0, 900));
        assert_eq!(*handed.borrow(), vec!["a,b"], "the retry's rows go on together, once");
        assert_eq!(log.borrow().events.last().unwrap(), "announce E:/zoo 2", "the announcement comes first");
    }

    #[test]
    fn an_empty_flush_does_nothing() {
        let log = std::cell::RefCell::new(Log::default());
        let t0 = Instant::now();
        let mut b = Batcher::new(Fake(&log), "E:/zoo", BATCH_EVERY, t0);
        b.flush(ms(t0, 1000));
        b.tick(ms(t0, 2000));
        assert!(log.borrow().events.is_empty());
    }
}

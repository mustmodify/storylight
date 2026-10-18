//! `library.sync.run` — Synchronize (#686): bring the catalog up to every folder of photos under the library root.
//!
//! No payload. The reply is `{ "task": <id> }` at once; the walk runs as a task (a chore on plain disk I/O, cancellable with
//! `task.cancel`), progress is "folder N of M", and `task/done` carries the report as its detail: "41 new folders, 12,804 new
//! photos", plus "3 folders not found" / "12 photos not found" when the disk lacks some, or "Nothing new". The catalog does
//! the work ([`storylight_catalog::Catalog::sync_library`]): rows are added, never changed, and nothing is deleted.
//!
//! One at a time: a second request while one runs is refused.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::json;
use storylight_catalog::{Catalog, SyncReport};
use storylight_pipeline::CancelFlag;

use crate::commands::{Ctx, Run};
use crate::tasks;

/// A Synchronize is running.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The catalog the job needs after the request has been answered, handed over once at startup by `commands::init_on`.
static CATALOG: OnceLock<Arc<Catalog>> = OnceLock::new();

pub fn init(cat: Arc<Catalog>) {
    let _ = CATALOG.set(cat);
}

pub fn enabled(ctx: &Ctx) -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("Synchronize is already running".into());
    }
    if ctx.cat.settings().library_root.trim().is_empty() {
        return Err("Choose the library folder in Settings first".into());
    }
    Ok(())
}

pub fn run(ctx: &Ctx) -> Result<Run, String> {
    enabled(ctx)?;
    let root = ctx.cat.settings().library_root.trim().to_string();
    let cat = CATALOG.get().cloned().ok_or("the catalog is not ready")?;
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("Synchronize is already running".into());
    }
    let spec = tasks::Spec { kind: "sync", label: "Synchronize".into(), resource: tasks::Resource::Io, class: tasks::Class::Chore, total: 0, writes_disk: false, };
    let id = tasks::spawn_job_task(spec, move |task| {
        let _running = Running;
        let cancel = CancelFlag::default();
        tasks::register_cancel(task, cancel.clone());
        let flag = cancel.shared();
        let report = cat
            .sync_library(&root, &flag, &mut |done, total| {
                tasks::set_total(task, total);
                tasks::progress(task, done);
            })
            ?;
        crate::applog::proc(&format!("synchronize: {}", report_text(&report)));
        if report.cancelled {
            return Err(storylight_pipeline::Cancelled.into());
        }
        Ok(report_text(&report))
    });
    Ok(Run::Done(json!({ "task": id, "by": ctx.msg.id })))
}

/// Clears [`RUNNING`] when the job ends, however it ends.
struct Running;
impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// 12804 as "12,804".
fn grouped(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n), if n == 1 { one } else { many })
}

/// What the task says when it is done.
pub fn report_text(r: &SyncReport) -> String {
    let mut parts = Vec::new();
    if r.new_folders > 0 || r.new_photos > 0 {
        parts.push(format!("{}, {}", plural(r.new_folders, "new folder", "new folders"), plural(r.new_photos, "new photo", "new photos")));
    }
    if r.missing_folders > 0 {
        parts.push(format!("{} not found", plural(r.missing_folders, "folder", "folders")));
    }
    if r.missing_photos > 0 {
        parts.push(format!("{} not found", plural(r.missing_photos, "photo", "photos")));
    }
    if parts.is_empty() {
        "Nothing new".into()
    } else {
        parts.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(nf: u32, np: u32, mf: u32, mp: u32) -> SyncReport {
        SyncReport { new_folders: nf, new_photos: np, missing_folders: mf, missing_photos: mp, ..Default::default() }
    }

    #[test]
    fn the_report_reads_as_the_toast_says_it() {
        assert_eq!(report_text(&report(41, 12804, 0, 0)), "41 new folders, 12,804 new photos");
        assert_eq!(report_text(&report(1, 1, 0, 0)), "1 new folder, 1 new photo");
        assert_eq!(report_text(&report(0, 0, 0, 0)), "Nothing new");
        assert_eq!(report_text(&report(2, 9, 3, 12)), "2 new folders, 9 new photos; 3 folders not found; 12 photos not found");
        assert_eq!(report_text(&report(0, 0, 1, 0)), "1 folder not found");
        assert_eq!(report_text(&report(0, 1_234_567, 0, 0)), "0 new folders, 1,234,567 new photos");
    }
}

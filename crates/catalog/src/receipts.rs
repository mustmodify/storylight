//! Export receipts (#1071): what was sent where, and when. One row per file an export made, kept in `export_receipts` (schema v37).
//!
//! A receipt lets the app say where a photo has been exported, replace an earlier export instead of duplicating it, and chain exports (an S3
//! address feeding Instagram). Nothing reads them on a screen yet. They are written through `commands::change` like every catalog write; an
//! export that Claude made also carries them in its history step ([`crate::Op::SetExported`]), so ONE undo takes the files and the receipts
//! away and a redo puts the receipts back. A receipt is the app's extra: the files are the product, so a failed receipt write never fails an export.

use anyhow::Result;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::{Catalog, CatalogTx};

/// One receipt, as the catalog keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportReceipt {
    /// The photo's catalog key.
    pub photo: String,
    /// The destination's short name (`local`).
    pub destination: String,
    /// Where the file ended up, as the destination names it (this computer: the file's catalog key).
    pub location: String,
    pub bytes: u64,
    /// FNV-1a 64 of the bytes, as 16 hex digits.
    pub fingerprint: String,
    /// When it was sent, milliseconds since 1970.
    pub at_ms: i64,
    /// The export task that made it: what an undo takes away together.
    pub task: u64,
}

impl CatalogTx<'_> {
    /// Add receipts. A receipt of the same task and location is already there: left as it is (a redo puts back what an undo took away).
    pub fn export_receipts_add(&self, rows: &[ExportReceipt]) -> Result<()> {
        let mut st = self.tx.prepare_cached(
            "INSERT OR IGNORE INTO export_receipts(photo, destination, location, bytes, fingerprint, at_ms, task) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for r in rows {
            st.execute(params![r.photo, r.destination, r.location, r.bytes as i64, r.fingerprint, r.at_ms, r.task as i64])?;
        }
        Ok(())
    }

    /// Take receipts away: the rows of the same task and location (what an undo of an export does).
    pub fn export_receipts_remove(&self, rows: &[ExportReceipt]) -> Result<()> {
        let mut st = self.tx.prepare_cached("DELETE FROM export_receipts WHERE task = ?1 AND location = ?2")?;
        for r in rows {
            st.execute(params![r.task as i64, r.location])?;
        }
        Ok(())
    }
}

impl Catalog {
    /// Where a photo has been exported, oldest first.
    pub fn export_receipts_of(&self, photo: &str) -> Result<Vec<ExportReceipt>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT photo, destination, location, bytes, fingerprint, at_ms, task FROM export_receipts WHERE photo = ?1 ORDER BY at_ms, id")?;
        let rows = st
            .query_map([photo], |r| {
                Ok(ExportReceipt { photo: r.get(0)?, destination: r.get(1)?, location: r.get(2)?, bytes: r.get::<_, i64>(3)? as u64, fingerprint: r.get(4)?, at_ms: r.get(5)?, task: r.get::<_, i64>(6)? as u64 })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}

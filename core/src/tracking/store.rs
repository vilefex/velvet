//! SQLite access for tracker accounts and entries.

use rusqlite::{params, OptionalExtension, Row};

use super::{TrackEntry, TrackSearchResult, TrackStatus, TrackerAccount};
use crate::db::Database;
use crate::error::{Result, VelvetError};

/// Raw entry row incl. the snapshot taken at the last successful sync.
#[derive(Debug, Clone)]
pub struct EntryRow {
    pub entry: TrackEntry,
    pub remote_entry_id: Option<String>,
    pub snap_status: Option<TrackStatus>,
    pub snap_progress: Option<f64>,
    pub snap_score: Option<f64>,
}

const ENTRY_COLS: &str = "e.id, e.manga_id, e.account_id, a.service, e.remote_id, e.title, e.remote_url,
    e.total_chapters, e.status, e.progress, e.score, e.last_synced, e.dirty, e.last_error,
    e.remote_entry_id, e.snap_status, e.snap_progress, e.snap_score";

fn entry_from_row(r: &Row<'_>) -> rusqlite::Result<EntryRow> {
    Ok(EntryRow {
        entry: TrackEntry {
            id: r.get(0)?,
            manga_id: r.get(1)?,
            account_id: r.get(2)?,
            service: r.get(3)?,
            remote_id: r.get(4)?,
            title: r.get(5)?,
            remote_url: r.get(6)?,
            total_chapters: r.get::<_, i64>(7)? as u32,
            status: TrackStatus::from_i64(r.get(8)?),
            progress: r.get(9)?,
            score: r.get(10)?,
            last_synced: r.get(11)?,
            dirty: r.get::<_, i64>(12)? != 0,
            last_error: r.get(13)?,
        },
        remote_entry_id: r.get(14)?,
        snap_status: r.get::<_, Option<i64>>(15)?.map(TrackStatus::from_i64),
        snap_progress: r.get(16)?,
        snap_score: r.get(17)?,
    })
}

fn account_from_row(r: &Row<'_>) -> rusqlite::Result<TrackerAccount> {
    Ok(TrackerAccount {
        id: r.get(0)?,
        service: r.get(1)?,
        user_id: r.get(2)?,
        username: r.get(3)?,
        needs_reauth: r.get::<_, i64>(4)? != 0,
        auto_sync: r.get::<_, i64>(5)? != 0,
        created_at: r.get(6)?,
        last_error: r.get(7)?,
    })
}

const ACCOUNT_COLS: &str = "id, service, user_id, username, needs_reauth, auto_sync, created_at, last_error";

impl Database {
    pub fn upsert_account(&self, service: &str, user_id: &str, username: &str, now: i64) -> Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO tracker_account (service, user_id, username, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (service, user_id) DO UPDATE SET username = excluded.username, needs_reauth = 0, last_error = NULL",
            params![service, user_id, username, now],
        )?;
        Ok(conn.query_row(
            "SELECT id FROM tracker_account WHERE service = ?1 AND user_id = ?2",
            params![service, user_id],
            |r| r.get(0),
        )?)
    }

    pub fn accounts(&self, service: Option<&str>) -> Result<Vec<TrackerAccount>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ACCOUNT_COLS} FROM tracker_account WHERE (?1 IS NULL OR service = ?1) ORDER BY service, id"
        ))?;
        let rows = stmt
            .query_map(params![service], account_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn account(&self, id: i64) -> Result<TrackerAccount> {
        let conn = self.lock();
        conn.query_row(
            &format!("SELECT {ACCOUNT_COLS} FROM tracker_account WHERE id = ?1"),
            params![id],
            account_from_row,
        )
        .optional()?
        .ok_or_else(|| VelvetError::NotFound(format!("tracker account {id}")))
    }

    pub fn delete_account(&self, id: i64) -> Result<()> {
        self.lock()
            .execute("DELETE FROM tracker_account WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn set_needs_reauth(&self, id: i64, value: bool) -> Result<()> {
        self.lock().execute(
            "UPDATE tracker_account SET needs_reauth = ?2 WHERE id = ?1",
            params![id, value as i64],
        )?;
        Ok(())
    }

    /// Why the account needs attention (`None` clears it).
    pub fn set_account_error(&self, id: i64, error: Option<&str>) -> Result<()> {
        self.lock().execute(
            "UPDATE tracker_account SET last_error = ?2 WHERE id = ?1",
            params![id, error],
        )?;
        Ok(())
    }

    pub fn set_account_auto_sync(&self, id: i64, value: bool) -> Result<()> {
        self.lock().execute(
            "UPDATE tracker_account SET auto_sync = ?2 WHERE id = ?1",
            params![id, value as i64],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_entry(
        &self,
        manga_id: i64,
        account_id: i64,
        found: &TrackSearchResult,
        status: TrackStatus,
        progress: f64,
        score: f64,
        snapshot: Option<(TrackStatus, f64, f64)>,
        remote_entry_id: Option<&str>,
    ) -> Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO tracker_entry (manga_id, account_id, remote_id, remote_entry_id, title, remote_url,
                total_chapters, status, progress, score, snap_status, snap_progress, snap_score, dirty, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 0, NULL)
             ON CONFLICT (manga_id, account_id) DO UPDATE SET
                remote_id = excluded.remote_id, remote_entry_id = excluded.remote_entry_id,
                title = excluded.title, remote_url = excluded.remote_url,
                total_chapters = excluded.total_chapters, status = excluded.status,
                progress = excluded.progress, score = excluded.score,
                snap_status = excluded.snap_status, snap_progress = excluded.snap_progress,
                snap_score = excluded.snap_score, dirty = 0, last_error = NULL",
            params![
                manga_id,
                account_id,
                found.remote_id,
                remote_entry_id,
                found.title,
                found.url,
                found.total_chapters as i64,
                status.to_i64(),
                progress,
                score,
                snapshot.map(|s| s.0.to_i64()),
                snapshot.map(|s| s.1),
                snapshot.map(|s| s.2)
            ],
        )?;
        Ok(conn.query_row(
            "SELECT id FROM tracker_entry WHERE manga_id = ?1 AND account_id = ?2",
            params![manga_id, account_id],
            |r| r.get(0),
        )?)
    }

    pub fn entry_row(&self, id: i64) -> Result<EntryRow> {
        let conn = self.lock();
        conn.query_row(
            &format!(
                "SELECT {ENTRY_COLS} FROM tracker_entry e JOIN tracker_account a ON a.id = e.account_id WHERE e.id = ?1"
            ),
            params![id],
            entry_from_row,
        )
        .optional()?
        .ok_or_else(|| VelvetError::NotFound(format!("tracker entry {id}")))
    }

    pub fn entries_for_manga(&self, manga_id: i64) -> Result<Vec<TrackEntry>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ENTRY_COLS} FROM tracker_entry e JOIN tracker_account a ON a.id = e.account_id
             WHERE e.manga_id = ?1 ORDER BY a.service, e.id"
        ))?;
        let rows = stmt
            .query_map(params![manga_id], entry_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().map(|r| r.entry).collect())
    }

    /// Entries that should follow reading progress automatically.
    pub fn auto_sync_entries(&self, manga_id: i64) -> Result<Vec<i64>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT e.id FROM tracker_entry e JOIN tracker_account a ON a.id = e.account_id
             WHERE e.manga_id = ?1 AND a.auto_sync = 1 AND a.needs_reauth = 0",
        )?;
        let rows = stmt
            .query_map(params![manga_id], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(rows)
    }

    pub fn dirty_entries(&self) -> Result<Vec<i64>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT e.id FROM tracker_entry e JOIN tracker_account a ON a.id = e.account_id
             WHERE e.dirty = 1 AND a.needs_reauth = 0 ORDER BY e.id",
        )?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(rows)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_sync(
        &self,
        id: i64,
        remote_entry_id: Option<&str>,
        title: &str,
        total: u32,
        status: TrackStatus,
        progress: f64,
        score: f64,
        now: i64,
    ) -> Result<()> {
        self.lock().execute(
            "UPDATE tracker_entry SET remote_entry_id = COALESCE(?2, remote_entry_id),
                title = CASE WHEN ?3 != '' THEN ?3 ELSE title END,
                total_chapters = CASE WHEN ?4 > 0 THEN ?4 ELSE total_chapters END,
                status = ?5, progress = ?6, score = ?7,
                snap_status = ?5, snap_progress = ?6, snap_score = ?7,
                last_synced = ?8, dirty = 0, last_error = NULL
             WHERE id = ?1",
            params![
                id,
                remote_entry_id,
                title,
                total as i64,
                status.to_i64(),
                progress,
                score,
                now
            ],
        )?;
        Ok(())
    }

    pub fn mark_entry_dirty(&self, id: i64, error: &str) -> Result<()> {
        self.lock().execute(
            "UPDATE tracker_entry SET dirty = 1, last_error = ?2 WHERE id = ?1",
            params![id, error],
        )?;
        Ok(())
    }

    pub fn set_entry_local(&self, id: i64, status: TrackStatus, score: f64) -> Result<()> {
        self.lock().execute(
            "UPDATE tracker_entry SET status = ?2, score = ?3 WHERE id = ?1",
            params![id, status.to_i64(), score],
        )?;
        Ok(())
    }

    pub fn delete_entry(&self, id: i64) -> Result<()> {
        self.lock()
            .execute("DELETE FROM tracker_entry WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Highest read chapter number (whole chapters), `0` when nothing was read.
    pub fn read_progress(&self, manga_id: i64) -> Result<f64> {
        let conn = self.lock();
        let max: Option<f64> = conn.query_row(
            "SELECT MAX(number) FROM chapter WHERE manga_id = ?1 AND read = 1 AND number >= 0",
            params![manga_id],
            |r| r.get(0),
        )?;
        Ok(max.unwrap_or(0.0).floor())
    }

    /// Marks every chapter numbered `<= progress` as read; returns how many changed.
    pub fn mark_read_up_to(&self, manga_id: i64, progress: f64) -> Result<u32> {
        let n = self.lock().execute(
            "UPDATE chapter SET read = 1 WHERE manga_id = ?1 AND read = 0 AND number >= 0 AND number <= ?2",
            params![manga_id, progress + 0.999],
        )?;
        Ok(n as u32)
    }

    /// Favourites that have no entry on `account_id` yet.
    pub fn favorites_without_entry(&self, account_id: i64) -> Result<Vec<(i64, String)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT m.id, m.title FROM manga m WHERE m.favorite = 1
             AND NOT EXISTS (SELECT 1 FROM tracker_entry e WHERE e.manga_id = m.id AND e.account_id = ?1)
             ORDER BY m.title COLLATE NOCASE",
        )?;
        let rows = stmt
            .query_map(params![account_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Manga ids that have unread→read changes pending for tracking, by chapter ids.
    pub fn manga_of_chapters(&self, chapter_ids: &[i64]) -> Result<Vec<i64>> {
        let conn = self.lock();
        let mut out: Vec<i64> = Vec::new();
        for id in chapter_ids {
            if let Some(m) = conn
                .query_row("SELECT manga_id FROM chapter WHERE id = ?1", params![id], |r| r.get(0))
                .optional()?
            {
                if !out.contains(&m) {
                    out.push(m);
                }
            }
        }
        Ok(out)
    }
}

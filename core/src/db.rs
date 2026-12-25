//! SQLite persistence (library, chapters, categories, history).

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::error::{Result, VelvetError};
use crate::models::*;

const MIGRATIONS: &[&str] = &[
    // v1
    r#"
    CREATE TABLE manga (
        id INTEGER PRIMARY KEY,
        source_id TEXT NOT NULL,
        url TEXT NOT NULL,
        title TEXT NOT NULL,
        author TEXT,
        artist TEXT,
        description TEXT,
        genres TEXT NOT NULL DEFAULT '[]',
        status INTEGER NOT NULL DEFAULT 0,
        cover_url TEXT,
        favorite INTEGER NOT NULL DEFAULT 0,
        date_added INTEGER NOT NULL DEFAULT 0,
        last_update INTEGER NOT NULL DEFAULT 0,
        UNIQUE (source_id, url)
    );
    CREATE INDEX manga_favorite ON manga (favorite);

    CREATE TABLE chapter (
        id INTEGER PRIMARY KEY,
        manga_id INTEGER NOT NULL REFERENCES manga (id) ON DELETE CASCADE,
        url TEXT NOT NULL,
        name TEXT NOT NULL,
        number REAL NOT NULL DEFAULT -1,
        scanlator TEXT,
        date_upload INTEGER NOT NULL DEFAULT 0,
        date_fetch INTEGER NOT NULL DEFAULT 0,
        read INTEGER NOT NULL DEFAULT 0,
        bookmark INTEGER NOT NULL DEFAULT 0,
        last_page_read INTEGER NOT NULL DEFAULT 0,
        source_order INTEGER NOT NULL DEFAULT 0,
        UNIQUE (manga_id, url)
    );
    CREATE INDEX chapter_manga ON chapter (manga_id);
    CREATE INDEX chapter_fetch ON chapter (date_fetch);

    CREATE TABLE category (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE,
        sort INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE manga_category (
        manga_id INTEGER NOT NULL REFERENCES manga (id) ON DELETE CASCADE,
        category_id INTEGER NOT NULL REFERENCES category (id) ON DELETE CASCADE,
        PRIMARY KEY (manga_id, category_id)
    );

    CREATE TABLE history (
        chapter_id INTEGER PRIMARY KEY REFERENCES chapter (id) ON DELETE CASCADE,
        read_at INTEGER NOT NULL
    );
    CREATE INDEX history_read_at ON history (read_at);
    "#,
    // v2: per-title translator choice + alternative translations of a chapter
    r#"
    ALTER TABLE manga ADD COLUMN translator TEXT;
    ALTER TABLE chapter ADD COLUMN alt INTEGER NOT NULL DEFAULT 0;
    "#,
    // v3: user settings (shown 18+ content, access tokens, ...) shared with extensions
    r#"
    CREATE TABLE setting (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    "#,
    // v4: tracking services - accounts (credentials live in the secret store, never here)
    // and the link between a library title and its entry on a tracker
    r#"
    CREATE TABLE tracker_account (
        id INTEGER PRIMARY KEY,
        service TEXT NOT NULL,
        user_id TEXT NOT NULL,
        username TEXT NOT NULL DEFAULT '',
        needs_reauth INTEGER NOT NULL DEFAULT 0,
        auto_sync INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER NOT NULL DEFAULT 0,
        UNIQUE (service, user_id)
    );
    CREATE TABLE tracker_entry (
        id INTEGER PRIMARY KEY,
        manga_id INTEGER NOT NULL REFERENCES manga (id) ON DELETE CASCADE,
        account_id INTEGER NOT NULL REFERENCES tracker_account (id) ON DELETE CASCADE,
        remote_id TEXT NOT NULL,
        remote_entry_id TEXT,
        title TEXT NOT NULL DEFAULT '',
        remote_url TEXT,
        total_chapters INTEGER NOT NULL DEFAULT 0,
        status INTEGER NOT NULL DEFAULT 0,
        progress REAL NOT NULL DEFAULT 0,
        score REAL NOT NULL DEFAULT 0,
        snap_status INTEGER,
        snap_progress REAL,
        snap_score REAL,
        last_synced INTEGER NOT NULL DEFAULT 0,
        dirty INTEGER NOT NULL DEFAULT 0,
        last_error TEXT,
        UNIQUE (manga_id, account_id)
    );
    CREATE INDEX tracker_entry_dirty ON tracker_entry (dirty);
    "#,
    // v5: offline downloads and per-source browse filter selections
    r#"
    CREATE TABLE download (
        chapter_id INTEGER PRIMARY KEY REFERENCES chapter (id) ON DELETE CASCADE,
        manga_id INTEGER NOT NULL REFERENCES manga (id) ON DELETE CASCADE,
        state INTEGER NOT NULL DEFAULT 0,
        position INTEGER NOT NULL DEFAULT 0,
        pages_total INTEGER NOT NULL DEFAULT 0,
        pages_done INTEGER NOT NULL DEFAULT 0,
        bytes INTEGER NOT NULL DEFAULT 0,
        error TEXT,
        created_at INTEGER NOT NULL DEFAULT 0,
        updated_at INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX download_state ON download (state, position);
    CREATE INDEX download_manga ON download (manga_id);
    CREATE TABLE source_filter (
        source_id TEXT PRIMARY KEY,
        selections TEXT NOT NULL,
        updated_at INTEGER NOT NULL DEFAULT 0
    );
    "#,
    // v6: download library (when a chapter finished, for "recently downloaded" ordering) and the
    // reason a tracker account needs attention. Existing rows keep their data; finished downloads
    // get their last update time as completion time.
    r#"
    ALTER TABLE download ADD COLUMN completed_at INTEGER NOT NULL DEFAULT 0;
    UPDATE download SET completed_at = updated_at WHERE state = 4;
    ALTER TABLE tracker_account ADD COLUMN last_error TEXT;
    "#,
    // v7: progress chosen by the user that has to replace the tracker's value on the next sync
    // (without it a lowered progress would be pulled straight back from the tracker).
    r#"
    ALTER TABLE tracker_entry ADD COLUMN progress_override REAL;
    "#,
];

/// Number of migrations, i.e. the `PRAGMA user_version` of an up-to-date database.
pub const SCHEMA_VERSION: usize = MIGRATIONS.len();

/// SQL predicate (alias `c` = chapter row) selecting the chapters that are shown
/// for a title: the chosen translator's chapters, or - when none is chosen (or the
/// choice no longer matches anything) - the source's default list, i.e. every
/// chapter that is not an alternative translation of another one.
///
/// A chapter's `scanlator` may name several teams (`"A, B"`). A translator matches when it is
/// one of those names, so choosing `A` also lists the chapters translated by `A` together with `B`
/// (`', ' || scanlator || ', '` contains `', ' || translator || ', '`).
const VISIBLE: &str = "(CASE
    WHEN (SELECT translator FROM manga WHERE id = c.manga_id) IS NULL
      OR NOT EXISTS (SELECT 1 FROM chapter x WHERE x.manga_id = c.manga_id
                     AND instr(', ' || COALESCE(x.scanlator, '') || ', ',
                               ', ' || (SELECT translator FROM manga WHERE id = c.manga_id) || ', ') > 0)
    THEN c.alt = 0
    ELSE instr(', ' || COALESCE(c.scanlator, '') || ', ',
               ', ' || (SELECT translator FROM manga WHERE id = c.manga_id) || ', ') > 0
  END)";

pub struct Database {
    conn: Mutex<Connection>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        let version: usize = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.execute_batch(&format!("PRAGMA user_version = {}", i + 1))?;
            tx.commit()?;
        }
        Ok(Self { conn: Mutex::new(conn) })
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    // ---------------------------------------------------------------- manga

    /// Inserts or updates a manga. Empty fields never overwrite existing data,
    /// so a thin listing entry does not wipe previously fetched details.
    pub fn upsert_manga(&self, m: &MangaInfo) -> Result<i64> {
        let conn = self.lock();
        let genres = serde_json::to_string(&m.genres)?;
        conn.execute(
            "INSERT INTO manga (source_id, url, title, author, artist, description, genres, status, cover_url)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (source_id, url) DO UPDATE SET
                title = CASE WHEN excluded.title != '' THEN excluded.title ELSE title END,
                author = COALESCE(NULLIF(excluded.author, ''), author),
                artist = COALESCE(NULLIF(excluded.artist, ''), artist),
                description = COALESCE(NULLIF(excluded.description, ''), description),
                genres = CASE WHEN excluded.genres != '[]' THEN excluded.genres ELSE genres END,
                status = CASE WHEN excluded.status != 0 THEN excluded.status ELSE status END,
                cover_url = COALESCE(NULLIF(excluded.cover_url, ''), cover_url)",
            params![
                m.source_id,
                m.url,
                m.title,
                m.author,
                m.artist,
                m.description,
                genres,
                m.status.to_i64(),
                m.cover_url
            ],
        )?;
        let id = conn.query_row(
            "SELECT id FROM manga WHERE source_id = ?1 AND url = ?2",
            params![m.source_id, m.url],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    /// `(id, favorite)` of a stored title.
    pub fn find_manga(&self, source_id: &str, url: &str) -> Result<Option<(i64, bool)>> {
        Ok(self
            .lock()
            .query_row(
                "SELECT id, favorite FROM manga WHERE source_id = ?1 AND url = ?2",
                params![source_id, url],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
            )
            .optional()?)
    }

    /// Adds a title to a category (created when missing) without touching its other categories.
    pub fn add_to_category(&self, manga_id: i64, name: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT OR IGNORE INTO category (name, sort) VALUES (?1, COALESCE((SELECT MAX(sort) + 1 FROM category), 0))",
            params![name],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO manga_category (manga_id, category_id)
             SELECT ?1, id FROM category WHERE name = ?2",
            params![manga_id, name],
        )?;
        Ok(())
    }

    pub fn get_manga(&self, id: i64) -> Result<StoredManga> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, source_id, url, title, author, artist, description, genres, status,
                    cover_url, favorite, date_added, last_update, translator
             FROM manga WHERE id = ?1",
            params![id],
            manga_from_row,
        )
        .optional()?
        .ok_or_else(|| VelvetError::NotFound(format!("manga {id}")))
    }

    pub fn set_favorite(&self, id: i64, favorite: bool, now: i64) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE manga SET favorite = ?2,
                date_added = CASE WHEN ?2 = 1 THEN ?3 ELSE date_added END
             WHERE id = ?1",
            params![id, favorite as i64, now],
        )?;
        Ok(())
    }

    pub fn touch_manga(&self, id: i64, now: i64) -> Result<()> {
        self.lock()
            .execute("UPDATE manga SET last_update = ?2 WHERE id = ?1", params![id, now])?;
        Ok(())
    }

    pub fn favorite_ids(&self) -> Result<Vec<i64>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT id FROM manga WHERE favorite = 1")?;
        let ids = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(ids)
    }

    pub fn library(&self, category: Option<i64>) -> Result<Vec<LibraryManga>> {
        let conn = self.lock();
        let sql = format!(
            "SELECT m.id, m.source_id, m.title, m.cover_url, m.last_update,
                (SELECT COUNT(*) FROM chapter c WHERE c.manga_id = m.id AND c.read = 0 AND {VISIBLE}),
                (SELECT COUNT(*) FROM chapter c WHERE c.manga_id = m.id AND {VISIBLE}),
                COALESCE((SELECT MAX(h.read_at) FROM history h
                          JOIN chapter c ON c.id = h.chapter_id WHERE c.manga_id = m.id), 0)
             FROM manga m
             WHERE m.favorite = 1
               AND (?1 IS NULL OR m.id IN (SELECT manga_id FROM manga_category WHERE category_id = ?1))
             ORDER BY m.title COLLATE NOCASE"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![category], |r| {
                Ok(LibraryManga {
                    id: r.get(0)?,
                    source_id: r.get(1)?,
                    title: r.get(2)?,
                    cover_url: r.get(3)?,
                    last_update: r.get(4)?,
                    unread_count: r.get::<_, i64>(5)? as u32,
                    total_count: r.get::<_, i64>(6)? as u32,
                    last_read_at: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // ------------------------------------------------------------- chapters

    /// Replaces the chapter list with the remote one, preserving read state.
    /// Returns the number of chapters that were not known before.
    pub fn sync_chapters(&self, manga_id: i64, remote: &[ChapterInfo], now: i64) -> Result<u32> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut new_count = 0u32;
        for (order, ch) in remote.iter().enumerate() {
            let existed: bool = tx
                .query_row(
                    "SELECT 1 FROM chapter WHERE manga_id = ?1 AND url = ?2",
                    params![manga_id, ch.url],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            if existed {
                tx.execute(
                    "UPDATE chapter SET name = ?3, number = ?4, scanlator = ?5,
                        date_upload = ?6, source_order = ?7, alt = ?8
                     WHERE manga_id = ?1 AND url = ?2",
                    params![
                        manga_id,
                        ch.url,
                        ch.name,
                        ch.number,
                        ch.scanlator,
                        ch.date_upload,
                        order as i64,
                        ch.alt as i64
                    ],
                )?;
            } else {
                tx.execute(
                    "INSERT INTO chapter (manga_id, url, name, number, scanlator, date_upload, date_fetch, source_order, alt)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        manga_id,
                        ch.url,
                        ch.name,
                        ch.number,
                        ch.scanlator,
                        ch.date_upload,
                        now,
                        order as i64,
                        ch.alt as i64
                    ],
                )?;
                if !ch.alt {
                    new_count += 1;
                }
            }
        }
        if !remote.is_empty() {
            let urls: std::collections::HashSet<&str> = remote.iter().map(|c| c.url.as_str()).collect();
            let known: Vec<(i64, String)> = {
                let mut stmt = tx.prepare("SELECT id, url FROM chapter WHERE manga_id = ?1")?;
                let rows = stmt
                    .query_map(params![manga_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };
            for (id, url) in known {
                // A chapter that vanished upstream but is stored on this device stays: deleting the
                // row would cascade into the download and destroy the offline copy.
                let downloaded: bool = tx
                    .query_row(
                        "SELECT 1 FROM download WHERE chapter_id = ?1 AND state = 4",
                        params![id],
                        |_| Ok(true),
                    )
                    .optional()?
                    .unwrap_or(false);
                if !urls.contains(url.as_str()) && !downloaded {
                    tx.execute("DELETE FROM chapter WHERE id = ?1", params![id])?;
                }
            }
        }
        tx.commit()?;
        Ok(new_count)
    }

    pub fn chapters(&self, manga_id: i64) -> Result<Vec<StoredChapter>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT c.id, c.manga_id, c.url, c.name, c.number, c.scanlator, c.date_upload, c.read, c.bookmark, c.last_page_read
             FROM chapter c WHERE c.manga_id = ?1 AND {VISIBLE} ORDER BY c.source_order ASC"
        ))?;
        let rows = stmt
            .query_map(params![manga_id], chapter_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Chapters of a title that are completely downloaded, in chapter-list order. Unlike
    /// [`chapters`](Self::chapters) this ignores the translator choice: whatever is on the device
    /// can be read.
    pub fn downloaded_chapters(&self, manga_id: i64) -> Result<Vec<StoredChapter>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT c.id, c.manga_id, c.url, c.name, c.number, c.scanlator, c.date_upload, c.read, c.bookmark, c.last_page_read
             FROM chapter c JOIN download d ON d.chapter_id = c.id
             WHERE c.manga_id = ?1 AND d.state = 4 ORDER BY c.source_order ASC, c.id ASC",
        )?;
        let rows = stmt
            .query_map(params![manga_id], chapter_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Translators that have at least one stored chapter, most chapters first. A chapter that
    /// several teams worked on (`"A, B"`) counts for each of them, so a team that mostly translates
    /// together with partners is not listed with a single chapter.
    pub fn translators(&self, manga_id: i64) -> Result<Vec<TranslatorInfo>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT scanlator, COUNT(*) FROM chapter
             WHERE manga_id = ?1 AND scanlator IS NOT NULL AND scanlator != ''
             GROUP BY scanlator",
        )?;
        let rows = stmt
            .query_map(params![manga_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u32))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut counts: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
        for (scanlator, n) in rows {
            let mut seen: Vec<&str> = Vec::new();
            for part in scanlator.split(", ").map(str::trim).filter(|p| !p.is_empty()) {
                if !seen.contains(&part) {
                    seen.push(part);
                    *counts.entry(part.to_string()).or_default() += n;
                }
            }
        }
        let mut list: Vec<TranslatorInfo> = counts
            .into_iter()
            .map(|(name, chapter_count)| TranslatorInfo { name, chapter_count })
            .collect();
        list.sort_by(|a, b| {
            b.chapter_count
                .cmp(&a.chapter_count)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(list)
    }

    /// Every stored user setting.
    pub fn settings(&self) -> Result<Vec<(String, String)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT key, value FROM setting")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Stores a setting; `None` removes it.
    pub fn set_setting(&self, key: &str, value: Option<&str>) -> Result<()> {
        let conn = self.lock();
        match value {
            Some(v) => {
                conn.execute(
                    "INSERT INTO setting (key, value) VALUES (?1, ?2)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    params![key, v],
                )?;
            }
            None => {
                conn.execute("DELETE FROM setting WHERE key = ?1", params![key])?;
            }
        }
        Ok(())
    }

    /// Picks the translator whose chapters are listed (`None` = source default).
    pub fn set_translator(&self, manga_id: i64, translator: Option<&str>) -> Result<()> {
        let translator = translator.map(str::trim).filter(|t| !t.is_empty());
        self.lock().execute(
            "UPDATE manga SET translator = ?2 WHERE id = ?1",
            params![manga_id, translator],
        )?;
        Ok(())
    }

    pub fn get_chapter(&self, id: i64) -> Result<StoredChapter> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, manga_id, url, name, number, scanlator, date_upload, read, bookmark, last_page_read
             FROM chapter WHERE id = ?1",
            params![id],
            chapter_from_row,
        )
        .optional()?
        .ok_or_else(|| VelvetError::NotFound(format!("chapter {id}")))
    }

    /// Stores reading progress and bumps the history entry.
    pub fn set_progress(&self, chapter_id: i64, last_page: u32, read: bool, now: i64) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE chapter SET last_page_read = ?2, read = CASE WHEN ?3 = 1 THEN 1 ELSE read END WHERE id = ?1",
            params![chapter_id, last_page, read as i64],
        )?;
        conn.execute(
            "INSERT INTO history (chapter_id, read_at) VALUES (?1, ?2)
             ON CONFLICT (chapter_id) DO UPDATE SET read_at = excluded.read_at",
            params![chapter_id, now],
        )?;
        Ok(())
    }

    pub fn mark_read(&self, chapter_ids: &[i64], read: bool) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        for id in chapter_ids {
            tx.execute(
                "UPDATE chapter SET read = ?2, last_page_read = CASE WHEN ?2 = 0 THEN 0 ELSE last_page_read END
                 WHERE id = ?1",
                params![id, read as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_bookmark(&self, chapter_id: i64, bookmark: bool) -> Result<()> {
        self.lock().execute(
            "UPDATE chapter SET bookmark = ?2 WHERE id = ?1",
            params![chapter_id, bookmark as i64],
        )?;
        Ok(())
    }

    // -------------------------------------------------- history and updates

    pub fn history(&self, limit: u32) -> Result<Vec<HistoryItem>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT c.id, m.id, m.title, m.cover_url, c.name, c.number, h.read_at
             FROM history h
             JOIN chapter c ON c.id = h.chapter_id
             JOIN manga m ON m.id = c.manga_id
             ORDER BY h.read_at DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok(HistoryItem {
                    chapter_id: r.get(0)?,
                    manga_id: r.get(1)?,
                    manga_title: r.get(2)?,
                    cover_url: r.get(3)?,
                    chapter_name: r.get(4)?,
                    chapter_number: r.get(5)?,
                    read_at: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn clear_history(&self) -> Result<()> {
        self.lock().execute("DELETE FROM history", [])?;
        Ok(())
    }

    pub fn recent_updates(&self, limit: u32) -> Result<Vec<UpdateItem>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT c.id, m.id, m.title, m.cover_url, c.name, c.read, c.date_fetch
             FROM chapter c JOIN manga m ON m.id = c.manga_id
             WHERE m.favorite = 1 AND c.date_fetch > m.date_added AND (CASE
                WHEN m.translator IS NULL
                  OR NOT EXISTS (SELECT 1 FROM chapter x WHERE x.manga_id = m.id
                                 AND instr(', ' || COALESCE(x.scanlator, '') || ', ', ', ' || m.translator || ', ') > 0)
                THEN c.alt = 0
                ELSE instr(', ' || COALESCE(c.scanlator, '') || ', ', ', ' || m.translator || ', ') > 0 END)
             ORDER BY c.date_fetch DESC, c.date_upload DESC, c.source_order ASC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok(UpdateItem {
                    chapter_id: r.get(0)?,
                    manga_id: r.get(1)?,
                    manga_title: r.get(2)?,
                    cover_url: r.get(3)?,
                    chapter_name: r.get(4)?,
                    read: r.get::<_, i64>(5)? != 0,
                    date_fetch: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // ----------------------------------------------------------- categories

    pub fn categories(&self) -> Result<Vec<LibraryCategory>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT id, name, sort FROM category ORDER BY sort, id")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(LibraryCategory {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    sort: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn create_category(&self, name: &str) -> Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO category (name, sort) VALUES (?1, COALESCE((SELECT MAX(sort) + 1 FROM category), 0))",
            params![name],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn rename_category(&self, id: i64, name: &str) -> Result<()> {
        self.lock()
            .execute("UPDATE category SET name = ?2 WHERE id = ?1", params![id, name])?;
        Ok(())
    }

    pub fn delete_category(&self, id: i64) -> Result<()> {
        self.lock().execute("DELETE FROM category WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn set_manga_categories(&self, manga_id: i64, category_ids: &[i64]) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM manga_category WHERE manga_id = ?1", params![manga_id])?;
        for cid in category_ids {
            tx.execute(
                "INSERT OR IGNORE INTO manga_category (manga_id, category_id) VALUES (?1, ?2)",
                params![manga_id, cid],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn manga_categories(&self, manga_id: i64) -> Result<Vec<i64>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT category_id FROM manga_category WHERE manga_id = ?1")?;
        let rows = stmt
            .query_map(params![manga_id], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(rows)
    }
}

fn manga_from_row(r: &Row<'_>) -> rusqlite::Result<StoredManga> {
    let genres: String = r.get(7)?;
    Ok(StoredManga {
        id: r.get(0)?,
        info: MangaInfo {
            source_id: r.get(1)?,
            url: r.get(2)?,
            title: r.get(3)?,
            author: r.get(4)?,
            artist: r.get(5)?,
            description: r.get(6)?,
            genres: serde_json::from_str(&genres).unwrap_or_default(),
            status: MangaStatus::from_i64(r.get(8)?),
            cover_url: r.get(9)?,
        },
        favorite: r.get::<_, i64>(10)? != 0,
        date_added: r.get(11)?,
        last_update: r.get(12)?,
        translator: r.get(13)?,
    })
}

fn chapter_from_row(r: &Row<'_>) -> rusqlite::Result<StoredChapter> {
    Ok(StoredChapter {
        id: r.get(0)?,
        manga_id: r.get(1)?,
        url: r.get(2)?,
        name: r.get(3)?,
        number: r.get(4)?,
        scanlator: r.get(5)?,
        date_upload: r.get(6)?,
        read: r.get::<_, i64>(7)? != 0,
        bookmark: r.get::<_, i64>(8)? != 0,
        last_page_read: r.get::<_, i64>(9)? as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manga(url: &str, title: &str) -> MangaInfo {
        MangaInfo {
            source_id: "src".into(),
            url: url.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    fn chapter(n: u32) -> ChapterInfo {
        ChapterInfo {
            url: format!("/c/{n}"),
            name: format!("Chapter {n}"),
            number: n as f64,
            scanlator: None,
            date_upload: 0,
            alt: false,
        }
    }

    #[test]
    fn upsert_keeps_existing_details() {
        let db = Database::open_in_memory().unwrap();
        let mut full = manga("/m/1", "One");
        full.author = Some("Author".into());
        full.genres = vec!["Action".into()];
        let id = db.upsert_manga(&full).unwrap();
        let id2 = db.upsert_manga(&manga("/m/1", "One")).unwrap();
        assert_eq!(id, id2);
        let stored = db.get_manga(id).unwrap();
        assert_eq!(stored.info.author.as_deref(), Some("Author"));
        assert_eq!(stored.info.genres, vec!["Action".to_string()]);
    }

    #[test]
    fn chapter_sync_preserves_read_state_and_counts_new() {
        let db = Database::open_in_memory().unwrap();
        let id = db.upsert_manga(&manga("/m/1", "One")).unwrap();
        db.set_favorite(id, true, 10).unwrap();
        assert_eq!(db.sync_chapters(id, &[chapter(2), chapter(1)], 100).unwrap(), 2);
        let chapters = db.chapters(id).unwrap();
        assert_eq!(chapters[0].number, 2.0);
        db.set_progress(chapters[0].id, 5, true, 200).unwrap();

        let new = db
            .sync_chapters(id, &[chapter(3), chapter(2), chapter(1)], 300)
            .unwrap();
        assert_eq!(new, 1);
        let chapters = db.chapters(id).unwrap();
        assert_eq!(chapters.len(), 3);
        assert!(chapters.iter().find(|c| c.number == 2.0).unwrap().read);

        let lib = db.library(None).unwrap();
        assert_eq!(lib[0].unread_count, 2);
        assert_eq!(db.history(10).unwrap().len(), 1);
        assert_eq!(db.recent_updates(10).unwrap().len(), 3);

        // chapters that disappeared remotely are removed
        db.sync_chapters(id, &[chapter(3)], 400).unwrap();
        assert_eq!(db.chapters(id).unwrap().len(), 1);
    }

    #[test]
    fn categories_filter_library() {
        let db = Database::open_in_memory().unwrap();
        let a = db.upsert_manga(&manga("/a", "A")).unwrap();
        let b = db.upsert_manga(&manga("/b", "B")).unwrap();
        db.set_favorite(a, true, 1).unwrap();
        db.set_favorite(b, true, 1).unwrap();
        let cat = db.create_category("Reading").unwrap();
        db.set_manga_categories(a, &[cat]).unwrap();
        assert_eq!(db.library(Some(cat)).unwrap().len(), 1);
        assert_eq!(db.library(None).unwrap().len(), 2);
        db.delete_category(cat).unwrap();
        assert_eq!(db.library(Some(cat)).unwrap().len(), 0);
    }

    #[test]
    fn translator_selection_filters_chapters() {
        let db = Database::open_in_memory().unwrap();
        let id = db.upsert_manga(&manga("/m/1", "One")).unwrap();
        let with = |n: u32, team: &str, alt: bool| ChapterInfo {
            url: format!("/c/{n}/{team}"),
            scanlator: Some(team.into()),
            alt,
            ..chapter(n)
        };
        let remote = [
            with(2, "A", false),
            with(2, "B", true),
            with(1, "A", false),
            with(1, "B", true),
            with(0, "B", true),
        ];
        // `new` counts only primary chapters
        assert_eq!(db.sync_chapters(id, &remote, 100).unwrap(), 2);
        // default list: no alternatives
        assert_eq!(db.chapters(id).unwrap().len(), 2);
        let t = db.translators(id).unwrap();
        assert_eq!((t[0].name.as_str(), t[0].chapter_count), ("B", 3));
        // picking B lists B's chapters only
        db.set_translator(id, Some("B")).unwrap();
        let list = db.chapters(id).unwrap();
        assert_eq!(list.len(), 3);
        assert!(list.iter().all(|c| c.scanlator.as_deref() == Some("B")));
        assert_eq!(db.get_manga(id).unwrap().translator.as_deref(), Some("B"));
        // a stale choice falls back to the default list
        db.set_translator(id, Some("Gone")).unwrap();
        assert_eq!(db.chapters(id).unwrap().len(), 2);
        db.set_translator(id, None).unwrap();
        assert_eq!(db.chapters(id).unwrap().len(), 2);
    }

    #[test]
    fn joint_translations_count_for_every_team() {
        let db = Database::open_in_memory().unwrap();
        let id = db.upsert_manga(&manga("/m/2", "Two")).unwrap();
        let with = |n: u32, team: &str, alt: bool| ChapterInfo {
            url: format!("/c/{n}/{team}"),
            scanlator: Some(team.into()),
            alt,
            ..chapter(n)
        };
        let mut remote = vec![with(0, "A", false)];
        for n in 1..=200 {
            remote.push(with(n, "A, B", n % 2 == 0));
            remote.push(with(n, "C", n % 2 == 1));
        }
        db.sync_chapters(id, &remote, 100).unwrap();
        let t = db.translators(id).unwrap();
        let count = |name: &str| t.iter().find(|x| x.name == name).unwrap().chapter_count;
        assert_eq!((count("A"), count("B"), count("C")), (201, 200, 200));
        // choosing A lists the solo and the joint uploads, B only the joint ones
        db.set_translator(id, Some("A")).unwrap();
        assert_eq!(db.chapters(id).unwrap().len(), 201);
        db.set_translator(id, Some("B")).unwrap();
        assert_eq!(db.chapters(id).unwrap().len(), 200);
        // a stored combined name keeps working
        db.set_translator(id, Some("A, B")).unwrap();
        assert_eq!(db.chapters(id).unwrap().len(), 200);
    }

    #[test]
    fn migrations_upgrade_a_v3_database_without_losing_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.sqlite");
        {
            // A database as shipped before tracking / downloads existed.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
            for (i, sql) in MIGRATIONS[..3].iter().enumerate() {
                conn.execute_batch(sql).unwrap();
                conn.execute_batch(&format!("PRAGMA user_version = {}", i + 1)).unwrap();
            }
            conn.execute(
                "INSERT INTO manga (id, source_id, url, title, favorite) VALUES (7, 's', '/m', 'Kept', 1)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chapter (id, manga_id, url, name, number, read) VALUES (9, 7, '/c', 'Ch 1', 1, 1)",
                [],
            )
            .unwrap();
            conn.execute("INSERT INTO setting (key, value) VALUES ('adult', '1')", [])
                .unwrap();
        }
        let db = Database::open(&path).unwrap();
        let version: usize = db.lock().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(db.library(None).unwrap()[0].title, "Kept");
        assert!(db.get_chapter(9).unwrap().read);
        assert_eq!(db.settings().unwrap(), vec![("adult".to_string(), "1".to_string())]);
        for table in ["tracker_account", "tracker_entry", "download", "source_filter"] {
            let n: i64 = db
                .lock()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "{table}");
        }
        // idempotent: reopening does not run anything twice
        drop(db);
        assert!(Database::open(&path).is_ok());
    }

    #[test]
    fn v6_keeps_existing_downloads_and_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v5.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
            for (i, sql) in MIGRATIONS[..5].iter().enumerate() {
                conn.execute_batch(sql).unwrap();
                conn.execute_batch(&format!("PRAGMA user_version = {}", i + 1)).unwrap();
            }
            conn.execute_batch(
                "INSERT INTO manga (id, source_id, url, title) VALUES (1, 's', '/m', 'T');
                 INSERT INTO chapter (id, manga_id, url, name) VALUES (2, 1, '/c', 'C');
                 INSERT INTO download (chapter_id, manga_id, state, pages_total, pages_done, bytes, created_at, updated_at)
                    VALUES (2, 1, 4, 3, 3, 30, 100, 555);
                 INSERT INTO tracker_account (id, service, user_id, username) VALUES (4, 'anilist', 'u', 'me');",
            )
            .unwrap();
        }
        let db = Database::open(&path).unwrap();
        let version: usize = db.lock().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let completed: i64 = db
            .lock()
            .query_row("SELECT completed_at FROM download WHERE chapter_id = 2", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(completed, 555);
        assert_eq!(db.list_downloads().unwrap().len(), 1);
        let account = db.account(4).unwrap();
        assert_eq!((account.username.as_str(), account.last_error), ("me", None));
        // opening an up-to-date database again changes nothing
        drop(db);
        assert_eq!(Database::open(&path).unwrap().list_downloads().unwrap().len(), 1);
    }
}

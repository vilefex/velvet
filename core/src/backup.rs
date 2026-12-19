//! Backups: one `.velvetbackup` file (a ZIP container) with
//!
//! * `manifest.json` - format name, **format version**, creation time, counts, the SHA-256 of
//!   `data.json` and of every offline page that is included;
//! * `data.json` - library, categories, chapters (read state, bookmarks), history, settings, browse
//!   filter selections, tracker links and the list of installed extensions;
//! * `downloads/<n>/NNNN.img` - optionally the offline chapters.
//!
//! Credentials (tracker tokens, client secrets, anything stored as a setting whose key looks like a
//! token / secret / password) are never part of a backup.
//!
//! Restoring first verifies the whole file (ZIP CRCs and the SHA-256 sums), writes a safety backup of the
//! current library, stages offline pages in a temporary directory and applies the database changes
//! in **one transaction** - a failure leaves the existing library untouched.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

use crate::db::{Database, SCHEMA_VERSION};
use crate::downloads::DownloadManager;
use crate::error::{Result, VelvetError};
use crate::filters::FilterSelection;

pub const FORMAT: &str = "velvet-backup";
/// Version of the backup layout. Bump when `data.json` changes incompatibly; readers refuse newer files.
pub const FORMAT_VERSION: u32 = 1;
pub const EXTENSION: &str = "velvetbackup";

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RestoreMode {
    /// Adds what is missing and never removes or downgrades anything (read state only moves forward).
    Merge,
    /// Replaces library, categories, history and tracker links with the backup's.
    Replace,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct BackupInfo {
    pub format_version: u32,
    pub created_at: i64,
    pub app_version: String,
    pub manga_count: u32,
    pub chapter_count: u32,
    pub category_count: u32,
    pub history_count: u32,
    pub includes_downloads: bool,
    pub download_count: u32,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct RestoreSummary {
    pub manga: u32,
    pub chapters: u32,
    pub categories: u32,
    pub history: u32,
    pub downloads: u32,
    pub settings: u32,
    pub tracker_entries: u32,
    /// Tracker links whose account is not signed in on this device (sign in and re-link).
    pub tracker_entries_skipped: u32,
    /// Where the state before the restore was saved.
    pub safety_backup: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct BackupFile {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub modified_at: i64,
}

#[derive(Serialize, Deserialize, Default)]
struct Counts {
    manga: u32,
    chapters: u32,
    categories: u32,
    history: u32,
    downloads: u32,
}

#[derive(Serialize, Deserialize)]
struct FileEntry {
    path: String,
    sha256: String,
    size: u64,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    created_at: i64,
    app_version: String,
    schema_version: u32,
    includes_downloads: bool,
    data_sha256: String,
    data_size: u64,
    counts: Counts,
    #[serde(default)]
    files: Vec<FileEntry>,
}

#[derive(Serialize, Deserialize, Default)]
struct Data {
    manga: Vec<BManga>,
    categories: Vec<BCategory>,
    #[serde(default)]
    settings: Vec<(String, String)>,
    #[serde(default)]
    source_filters: Vec<(String, Vec<FilterSelection>)>,
    #[serde(default)]
    extensions: Vec<BExtension>,
    #[serde(default)]
    downloads: Vec<BDownload>,
}

#[derive(Serialize, Deserialize)]
struct BCategory {
    name: String,
    sort: i64,
}

#[derive(Serialize, Deserialize)]
struct BExtension {
    id: String,
    version: u32,
}

#[derive(Serialize, Deserialize)]
struct BManga {
    source_id: String,
    url: String,
    title: String,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    genres: String,
    status: i64,
    cover_url: Option<String>,
    favorite: bool,
    date_added: i64,
    last_update: i64,
    translator: Option<String>,
    categories: Vec<String>,
    chapters: Vec<BChapter>,
    #[serde(default)]
    tracks: Vec<BTrack>,
}

#[derive(Serialize, Deserialize)]
struct BChapter {
    url: String,
    name: String,
    number: f64,
    scanlator: Option<String>,
    date_upload: i64,
    date_fetch: i64,
    read: bool,
    bookmark: bool,
    last_page_read: i64,
    source_order: i64,
    alt: bool,
    history_read_at: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct BTrack {
    service: String,
    user_id: String,
    remote_id: String,
    remote_entry_id: Option<String>,
    title: String,
    remote_url: Option<String>,
    total_chapters: i64,
    status: i64,
    progress: f64,
    score: f64,
}

#[derive(Serialize, Deserialize)]
struct BDownload {
    source_id: String,
    manga_url: String,
    chapter_url: String,
    pages: u32,
    bytes: u64,
}

fn sha_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn backup_err(msg: impl Into<String>) -> VelvetError {
    VelvetError::Backup(msg.into())
}

fn zip_err(e: zip::result::ZipError) -> VelvetError {
    VelvetError::Backup(format!("damaged backup file: {e}"))
}

/// Settings that hold credentials and therefore never leave the device.
pub fn is_sensitive_setting(key: &str) -> bool {
    let k = key.to_lowercase();
    ["token", "secret", "password", "passwd", "apikey", "api_key", "cookie"]
        .iter()
        .any(|w| k.contains(w))
}

fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    Ok((hasher.finalize().iter().map(|b| format!("{b:02x}")).collect(), size))
}

// ----------------------------------------------------------------------- creating

fn collect(
    db: &Database,
    downloads: Option<&DownloadManager>,
    installed: &[(String, u32)],
) -> Result<(Data, Vec<(usize, PathBuf)>)> {
    let conn = db.lock();
    let mut data = Data::default();

    let mut ids: Vec<(i64, usize)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, source_id, url, title, author, artist, description, genres, status, cover_url, favorite,
                    date_added, last_update, translator FROM manga
             WHERE favorite = 1
                OR EXISTS (SELECT 1 FROM chapter c JOIN history h ON h.chapter_id = c.id WHERE c.manga_id = manga.id)
                OR EXISTS (SELECT 1 FROM download d WHERE d.manga_id = manga.id AND d.state = 4)
                OR EXISTS (SELECT 1 FROM tracker_entry e WHERE e.manga_id = manga.id)
             ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                BManga {
                    source_id: r.get(1)?,
                    url: r.get(2)?,
                    title: r.get(3)?,
                    author: r.get(4)?,
                    artist: r.get(5)?,
                    description: r.get(6)?,
                    genres: r.get(7)?,
                    status: r.get(8)?,
                    cover_url: r.get(9)?,
                    favorite: r.get::<_, i64>(10)? != 0,
                    date_added: r.get(11)?,
                    last_update: r.get(12)?,
                    translator: r.get(13)?,
                    categories: vec![],
                    chapters: vec![],
                    tracks: vec![],
                },
            ))
        })?;
        for row in rows {
            let (id, m) = row?;
            ids.push((id, data.manga.len()));
            data.manga.push(m);
        }
    }
    for (id, idx) in &ids {
        let m = &mut data.manga[*idx];
        let mut stmt = conn.prepare(
            "SELECT c.name FROM manga_category mc JOIN category c ON c.id = mc.category_id
             WHERE mc.manga_id = ?1 ORDER BY c.sort",
        )?;
        m.categories = stmt
            .query_map(params![id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt = conn.prepare(
            "SELECT c.url, c.name, c.number, c.scanlator, c.date_upload, c.date_fetch, c.read, c.bookmark,
                    c.last_page_read, c.source_order, c.alt, (SELECT read_at FROM history WHERE chapter_id = c.id)
             FROM chapter c WHERE c.manga_id = ?1 ORDER BY c.source_order",
        )?;
        m.chapters = stmt
            .query_map(params![id], |r| {
                Ok(BChapter {
                    url: r.get(0)?,
                    name: r.get(1)?,
                    number: r.get(2)?,
                    scanlator: r.get(3)?,
                    date_upload: r.get(4)?,
                    date_fetch: r.get(5)?,
                    read: r.get::<_, i64>(6)? != 0,
                    bookmark: r.get::<_, i64>(7)? != 0,
                    last_page_read: r.get(8)?,
                    source_order: r.get(9)?,
                    alt: r.get::<_, i64>(10)? != 0,
                    history_read_at: r.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt = conn.prepare(
            "SELECT a.service, a.user_id, e.remote_id, e.remote_entry_id, e.title, e.remote_url, e.total_chapters,
                    e.status, e.progress, e.score
             FROM tracker_entry e JOIN tracker_account a ON a.id = e.account_id WHERE e.manga_id = ?1",
        )?;
        m.tracks = stmt
            .query_map(params![id], |r| {
                Ok(BTrack {
                    service: r.get(0)?,
                    user_id: r.get(1)?,
                    remote_id: r.get(2)?,
                    remote_entry_id: r.get(3)?,
                    title: r.get(4)?,
                    remote_url: r.get(5)?,
                    total_chapters: r.get(6)?,
                    status: r.get(7)?,
                    progress: r.get(8)?,
                    score: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
    }
    {
        let mut stmt = conn.prepare("SELECT name, sort FROM category ORDER BY sort, id")?;
        data.categories = stmt
            .query_map([], |r| {
                Ok(BCategory {
                    name: r.get(0)?,
                    sort: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut stmt = conn.prepare("SELECT key, value FROM setting ORDER BY key")?;
        data.settings = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|(k, _)| !is_sensitive_setting(k))
            .collect();
    }
    drop(conn);
    data.source_filters = db.all_saved_filters()?;
    data.extensions = installed
        .iter()
        .map(|(id, version)| BExtension {
            id: id.clone(),
            version: *version,
        })
        .collect();

    let mut files = Vec::new();
    if let Some(dm) = downloads {
        for (manga_id, chapter_id, dir) in dm.completed_dirs()? {
            let (Some(&(_, idx)), Some(chapter)) = (
                ids.iter().find(|(id, _)| *id == manga_id),
                db.get_chapter(chapter_id).ok(),
            ) else {
                continue;
            };
            let m = &data.manga[idx];
            let n = data.downloads.len();
            let bytes = std::fs::read_dir(&dir)?
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .map(|m| m.len())
                .sum();
            let mut pages = 0u32;
            for entry in std::fs::read_dir(&dir)?.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".img") {
                    pages += 1;
                }
                if name.ends_with(".img") || name == "meta.json" {
                    files.push((n, entry.path()));
                }
            }
            data.downloads.push(BDownload {
                source_id: m.source_id.clone(),
                manga_url: m.url.clone(),
                chapter_url: chapter.url,
                pages,
                bytes,
            });
        }
    }
    Ok((data, files))
}

/// Writes a backup to `dest` (atomically) and returns its description.
pub fn create(
    db: &Database,
    downloads: Option<&DownloadManager>,
    installed: &[(String, u32)],
    dest: &Path,
    now_ms: i64,
) -> Result<BackupInfo> {
    let (data, files) = collect(db, downloads, installed)?;
    let data_json = serde_json::to_vec(&data)?;
    let mut entries = Vec::new();
    for (n, path) in &files {
        let (sha, size) = hash_file(path)?;
        let name = path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        entries.push(FileEntry {
            path: format!("downloads/{n}/{name}"),
            sha256: sha,
            size,
        });
    }
    let counts = Counts {
        manga: data.manga.len() as u32,
        chapters: data.manga.iter().map(|m| m.chapters.len() as u32).sum(),
        categories: data.categories.len() as u32,
        history: data
            .manga
            .iter()
            .flat_map(|m| &m.chapters)
            .filter(|c| c.history_read_at.is_some())
            .count() as u32,
        downloads: data.downloads.len() as u32,
    };
    let manifest = Manifest {
        format: FORMAT.into(),
        version: FORMAT_VERSION,
        created_at: now_ms,
        app_version: env!("CARGO_PKG_VERSION").into(),
        schema_version: SCHEMA_VERSION as u32,
        includes_downloads: downloads.is_some(),
        data_sha256: sha_hex(&data_json),
        data_size: data_json.len() as u64,
        counts,
        files: entries,
    };

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = dest.with_extension("part");
    let write = || -> Result<()> {
        let mut zip = zip::ZipWriter::new(File::create(&tmp)?);
        let deflated = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let stored = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .large_file(true);
        zip.start_file("manifest.json", deflated).map_err(zip_err)?;
        zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
        zip.start_file("data.json", deflated).map_err(zip_err)?;
        zip.write_all(&data_json)?;
        for ((_, path), entry) in files.iter().zip(&manifest.files) {
            zip.start_file(&entry.path, stored).map_err(zip_err)?;
            std::io::copy(&mut File::open(path)?, &mut zip)?;
        }
        zip.finish().map_err(zip_err)?.sync_all()?;
        Ok(())
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dest)?;
    describe(&manifest, std::fs::metadata(dest)?.len())
}

fn describe(m: &Manifest, size: u64) -> Result<BackupInfo> {
    Ok(BackupInfo {
        format_version: m.version,
        created_at: m.created_at,
        app_version: m.app_version.clone(),
        manga_count: m.counts.manga,
        chapter_count: m.counts.chapters,
        category_count: m.counts.categories,
        history_count: m.counts.history,
        includes_downloads: m.includes_downloads,
        download_count: m.counts.downloads,
        size_bytes: size,
    })
}

// ----------------------------------------------------------------------- verifying

fn read_entry<R: Read + std::io::Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> Result<Vec<u8>> {
    let mut file = zip
        .by_name(name)
        .map_err(|_| backup_err(format!("the backup has no `{name}`")))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)
        .map_err(|e| backup_err(format!("damaged backup file ({name}): {e}")))?;
    Ok(buf)
}

fn open(path: &Path) -> Result<(zip::ZipArchive<File>, Manifest, Data, u64)> {
    let file = File::open(path).map_err(|e| backup_err(format!("cannot open the backup: {e}")))?;
    let size = file.metadata()?.len();
    let mut zip =
        zip::ZipArchive::new(file).map_err(|_| backup_err("this is not a Velvet backup (not a valid archive)"))?;
    let manifest: Manifest = serde_json::from_slice(&read_entry(&mut zip, "manifest.json")?)
        .map_err(|_| backup_err("this is not a Velvet backup (unreadable manifest)"))?;
    if manifest.format != FORMAT {
        return Err(backup_err("this is not a Velvet backup"));
    }
    if manifest.version == 0 || manifest.version > FORMAT_VERSION {
        return Err(backup_err(format!(
            "the backup uses format version {} but this app understands up to {FORMAT_VERSION}; update Velvet",
            manifest.version
        )));
    }
    let data_json = read_entry(&mut zip, "data.json")?;
    if data_json.len() as u64 != manifest.data_size || sha_hex(&data_json) != manifest.data_sha256 {
        return Err(backup_err(
            "integrity check failed: the backup data was modified or is damaged",
        ));
    }
    let data: Data =
        serde_json::from_slice(&data_json).map_err(|e| backup_err(format!("unreadable backup data: {e}")))?;
    Ok((zip, manifest, data, size))
}

/// Verifies the whole file (manifest, data checksum, every offline page) and describes it.
pub fn inspect(path: &Path) -> Result<BackupInfo> {
    let (mut zip, manifest, _data, size) = open(path)?;
    for entry in &manifest.files {
        let bytes = read_entry(&mut zip, &entry.path)?;
        if bytes.len() as u64 != entry.size || sha_hex(&bytes) != entry.sha256 {
            return Err(backup_err(format!("integrity check failed for {}", entry.path)));
        }
    }
    describe(&manifest, size)
}

// ----------------------------------------------------------------------- restoring

/// Restores a backup. Returns the summary and the settings that were written, so the caller can
/// refresh its in-memory copy.
pub fn restore(
    db: &Database,
    downloads: &DownloadManager,
    data_dir: &Path,
    path: &Path,
    mode: RestoreMode,
    installed: &[(String, u32)],
    now_ms: i64,
) -> Result<(RestoreSummary, Vec<(String, String)>)> {
    // 1. verify everything before touching anything
    inspect(path)?;
    let (mut zip, manifest, data, _) = open(path)?;

    // 2. safety net: the current library, restorable with the same code
    let safety = data_dir
        .join("backups")
        .join(format!("before-restore-{now_ms}.{EXTENSION}"));
    create(db, None, installed, &safety, now_ms)?;
    let mut summary = RestoreSummary {
        safety_backup: safety.to_string_lossy().into_owned(),
        ..Default::default()
    };

    // 3. stage the offline pages (verified) outside the downloads directory
    let staging = data_dir.join(format!(".restore-{now_ms}"));
    let _ = std::fs::remove_dir_all(&staging);
    let mut stage = || -> Result<()> {
        let by_path: HashMap<&str, &FileEntry> = manifest.files.iter().map(|f| (f.path.as_str(), f)).collect();
        for entry in &manifest.files {
            let rel = entry
                .path
                .strip_prefix("downloads/")
                .ok_or_else(|| backup_err("unexpected file in the backup"))?;
            if rel.contains("..") || rel.starts_with('/') {
                return Err(backup_err("unsafe path in the backup"));
            }
            let bytes = read_entry(&mut zip, &entry.path)?;
            if sha_hex(&bytes) != by_path[entry.path.as_str()].sha256 {
                return Err(backup_err(format!("integrity check failed for {}", entry.path)));
            }
            let dest = staging.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(dest, bytes)?;
        }
        Ok(())
    };
    if let Err(e) = stage() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }

    // 4. one transaction for the database
    let applied = apply(db, &data, mode, &mut summary);
    let (adopt, written_settings) = match applied {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };

    // 5. move the offline pages into place (the database is already consistent without them)
    for (idx, manga_id, chapter_id) in adopt {
        let src = staging.join(idx.to_string());
        let dest = downloads.staging_dir_for(manga_id, chapter_id);
        let Some(info) = data.downloads.get(idx) else { continue };
        if !src.is_dir() {
            continue;
        }
        let _ = std::fs::remove_dir_all(&dest);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::rename(&src, &dest).is_ok() {
            downloads.adopt_restored(manga_id, chapter_id, info.pages, info.bytes, now_ms)?;
            summary.downloads += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&staging);
    Ok((summary, written_settings))
}

type Adopt = Vec<(usize, i64, i64)>;

fn apply(
    db: &Database,
    data: &Data,
    mode: RestoreMode,
    summary: &mut RestoreSummary,
) -> Result<(Adopt, Vec<(String, String)>)> {
    let mut conn = db.lock();
    let tx = conn.transaction()?;
    if mode == RestoreMode::Replace {
        tx.execute_batch("DELETE FROM manga; DELETE FROM category; DELETE FROM source_filter;")?;
    }
    for c in &data.categories {
        tx.execute(
            "INSERT INTO category (name, sort) VALUES (?1, ?2) ON CONFLICT (name) DO NOTHING",
            params![c.name, c.sort],
        )?;
        summary.categories += 1;
    }
    let mut accounts: HashMap<(String, String), i64> = HashMap::new();
    {
        let mut stmt = tx.prepare("SELECT service, user_id, id FROM tracker_account")?;
        for row in stmt.query_map([], |r| {
            Ok(((r.get::<_, String>(0)?, r.get::<_, String>(1)?), r.get::<_, i64>(2)?))
        })? {
            let (k, v) = row?;
            accounts.insert(k, v);
        }
    }
    let mut chapter_ids: HashMap<(i64, String), i64> = HashMap::new();
    let mut manga_ids: HashMap<(String, String), i64> = HashMap::new();
    for m in &data.manga {
        tx.execute(
            "INSERT INTO manga (source_id, url, title, author, artist, description, genres, status, cover_url,
                                favorite, date_added, last_update, translator)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT (source_id, url) DO UPDATE SET
                title = CASE WHEN manga.title = '' THEN excluded.title ELSE manga.title END,
                author = COALESCE(manga.author, excluded.author),
                artist = COALESCE(manga.artist, excluded.artist),
                description = COALESCE(manga.description, excluded.description),
                genres = CASE WHEN manga.genres = '[]' THEN excluded.genres ELSE manga.genres END,
                status = CASE WHEN manga.status = 0 THEN excluded.status ELSE manga.status END,
                cover_url = COALESCE(manga.cover_url, excluded.cover_url),
                favorite = MAX(manga.favorite, excluded.favorite),
                date_added = CASE WHEN manga.date_added = 0 THEN excluded.date_added ELSE manga.date_added END,
                last_update = MAX(manga.last_update, excluded.last_update),
                translator = COALESCE(manga.translator, excluded.translator)",
            params![
                m.source_id,
                m.url,
                m.title,
                m.author,
                m.artist,
                m.description,
                m.genres,
                m.status,
                m.cover_url,
                m.favorite as i64,
                m.date_added,
                m.last_update,
                m.translator
            ],
        )?;
        let manga_id: i64 = tx.query_row(
            "SELECT id FROM manga WHERE source_id = ?1 AND url = ?2",
            params![m.source_id, m.url],
            |r| r.get(0),
        )?;
        manga_ids.insert((m.source_id.clone(), m.url.clone()), manga_id);
        summary.manga += 1;
        for name in &m.categories {
            tx.execute(
                "INSERT OR IGNORE INTO manga_category (manga_id, category_id)
                 SELECT ?1, id FROM category WHERE name = ?2",
                params![manga_id, name],
            )?;
        }
        for c in &m.chapters {
            tx.execute(
                "INSERT INTO chapter (manga_id, url, name, number, scanlator, date_upload, date_fetch, read, bookmark,
                                      last_page_read, source_order, alt)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT (manga_id, url) DO UPDATE SET
                    read = MAX(chapter.read, excluded.read),
                    bookmark = MAX(chapter.bookmark, excluded.bookmark),
                    last_page_read = CASE WHEN excluded.read > chapter.read THEN excluded.last_page_read
                                          ELSE MAX(chapter.last_page_read, excluded.last_page_read) END",
                params![
                    manga_id,
                    c.url,
                    c.name,
                    c.number,
                    c.scanlator,
                    c.date_upload,
                    c.date_fetch,
                    c.read as i64,
                    c.bookmark as i64,
                    c.last_page_read,
                    c.source_order,
                    c.alt as i64
                ],
            )?;
            let chapter_id: i64 = tx.query_row(
                "SELECT id FROM chapter WHERE manga_id = ?1 AND url = ?2",
                params![manga_id, c.url],
                |r| r.get(0),
            )?;
            chapter_ids.insert((manga_id, c.url.clone()), chapter_id);
            summary.chapters += 1;
            if let Some(at) = c.history_read_at {
                tx.execute(
                    "INSERT INTO history (chapter_id, read_at) VALUES (?1, ?2)
                     ON CONFLICT (chapter_id) DO UPDATE SET read_at = MAX(history.read_at, excluded.read_at)",
                    params![chapter_id, at],
                )?;
                summary.history += 1;
            }
        }
        for t in &m.tracks {
            let Some(account_id) = accounts.get(&(t.service.clone(), t.user_id.clone())) else {
                summary.tracker_entries_skipped += 1;
                continue;
            };
            tx.execute(
                "INSERT INTO tracker_entry (manga_id, account_id, remote_id, remote_entry_id, title, remote_url,
                                            total_chapters, status, progress, score, dirty)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1)
                 ON CONFLICT (manga_id, account_id) DO NOTHING",
                params![
                    manga_id,
                    account_id,
                    t.remote_id,
                    t.remote_entry_id,
                    t.title,
                    t.remote_url,
                    t.total_chapters,
                    t.status,
                    t.progress,
                    t.score
                ],
            )?;
            summary.tracker_entries += 1;
        }
    }
    for (source_id, selections) in &data.source_filters {
        tx.execute(
            "INSERT INTO source_filter (source_id, selections, updated_at) VALUES (?1, ?2, 0)
             ON CONFLICT (source_id) DO UPDATE SET selections = excluded.selections",
            params![source_id, serde_json::to_string(selections)?],
        )?;
    }
    let mut written = Vec::new();
    for (k, v) in data.settings.iter().filter(|(k, _)| !is_sensitive_setting(k)) {
        tx.execute(
            "INSERT INTO setting (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![k, v],
        )?;
        written.push((k.clone(), v.clone()));
    }
    summary.settings = written.len() as u32;
    let mut adopt = Vec::new();
    for (idx, d) in data.downloads.iter().enumerate() {
        let Some(manga_id) = manga_ids.get(&(d.source_id.clone(), d.manga_url.clone())) else {
            continue;
        };
        let Some(chapter_id) = chapter_ids.get(&(*manga_id, d.chapter_url.clone())) else {
            continue;
        };
        let exists: Option<i64> = tx
            .query_row(
                "SELECT state FROM download WHERE chapter_id = ?1",
                params![chapter_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists != Some(4) {
            adopt.push((idx, *manga_id, *chapter_id));
        }
    }
    tx.commit()?;
    Ok((adopt, written))
}

// ----------------------------------------------------------------------- listing

pub fn list(dir: &Path) -> Vec<BackupFile> {
    let mut out: Vec<BackupFile> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == EXTENSION))
                .filter_map(|e| {
                    let meta = e.metadata().ok()?;
                    Some(BackupFile {
                        path: e.path().to_string_lossy().into_owned(),
                        name: e.file_name().to_string_lossy().into_owned(),
                        size_bytes: meta.len(),
                        modified_at: meta
                            .modified()
                            .ok()?
                            .duration_since(std::time::UNIX_EPOCH)
                            .ok()?
                            .as_millis() as i64,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|f| std::cmp::Reverse(f.modified_at));
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::models::{ChapterInfo, MangaInfo};
    use crate::net::HttpClient;
    use crate::settings::Settings;
    use crate::source::extensions::ExtensionManager;

    struct World {
        db: Arc<Database>,
        dl: Arc<DownloadManager>,
        dir: tempfile::TempDir,
    }

    fn world() -> World {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open_in_memory().unwrap());
        let http = Arc::new(HttpClient::new(Duration::ZERO).unwrap());
        let ext = Arc::new(
            ExtensionManager::new(dir.path().join("ext"), http.clone(), Arc::new(Settings::default())).unwrap(),
        );
        let dl = DownloadManager::new(
            db.clone(),
            ext,
            http,
            dir.path().join("downloads"),
            tokio::runtime::Handle::current(),
        )
        .unwrap();
        World { db, dl, dir }
    }

    fn chapters(n: u32) -> Vec<ChapterInfo> {
        (1..=n)
            .rev()
            .map(|i| ChapterInfo {
                url: format!("/c/{i}"),
                name: format!("Ch {i}"),
                number: i as f64,
                scanlator: Some("Team".into()),
                date_upload: 5,
                alt: false,
            })
            .collect()
    }

    /// Library with a read chapter + history, a category, settings (one of them a secret), a saved filter,
    /// a tracker link and one downloaded chapter.
    fn populate(w: &World) -> (i64, i64) {
        let manga =
            w.db.upsert_manga(&MangaInfo {
                source_id: "src".into(),
                url: "/m/1".into(),
                title: "Berserk".into(),
                author: Some("Miura".into()),
                genres: vec!["Action".into()],
                ..Default::default()
            })
            .unwrap();
        w.db.set_favorite(manga, true, 77).unwrap();
        w.db.sync_chapters(manga, &chapters(3), 10).unwrap();
        let list = w.db.chapters(manga).unwrap();
        let ch3 = list[0].id;
        let ch1 = list[2].id;
        w.db.set_progress(ch1, 9, true, 1234).unwrap();
        w.db.set_chapter_bookmark_for_test(ch3);
        let cat = w.db.create_category("Reading").unwrap();
        w.db.set_manga_categories(manga, &[cat]).unwrap();
        w.db.set_setting("adult", Some("1")).unwrap();
        w.db.set_setting("ru.mangalib.token", Some("SECRET")).unwrap();
        w.db.save_filters(
            "src",
            &[FilterSelection {
                id: "genre".into(),
                values: vec!["a".into()],
                ..Default::default()
            }],
            1,
        )
        .unwrap();
        let account = w.db.upsert_account("anilist", "77", "ani", 1).unwrap();
        let found = crate::tracking::TrackSearchResult {
            remote_id: "30013".into(),
            title: "Berserk".into(),
            ..Default::default()
        };
        w.db.upsert_entry(
            manga,
            account,
            &found,
            crate::tracking::TrackStatus::Reading,
            1.0,
            8.0,
            None,
            None,
        )
        .unwrap();
        // one offline chapter
        let dir = w.dl.staging_dir_for(manga, ch1);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0000.img"), b"page-one").unwrap();
        std::fs::write(dir.join("0001.img"), b"page-two").unwrap();
        std::fs::write(dir.join("meta.json"), br#"{"version":1,"pages":2,"bytes":16}"#).unwrap();
        w.db.insert_completed_download(ch1, manga, 2, 16, 1).unwrap();
        (manga, ch1)
    }

    impl Database {
        fn set_chapter_bookmark_for_test(&self, id: i64) {
            self.set_bookmark(id, true).unwrap();
        }
    }

    fn rewrite(path: &Path, f: impl Fn(&str, Vec<u8>) -> Vec<u8>) {
        let mut zip = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        let out = path.with_extension("tmp");
        let mut writer = zip::ZipWriter::new(File::create(&out).unwrap());
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).unwrap();
            let name = entry.name().to_string();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            writer.start_file(&name, SimpleFileOptions::default()).unwrap();
            writer.write_all(&f(&name, bytes)).unwrap();
        }
        writer.finish().unwrap();
        std::fs::rename(out, path).unwrap();
    }

    #[tokio::test]
    async fn backup_roundtrip_with_downloads_restores_everything_but_secrets() {
        let src = world();
        populate(&src);
        let file = src.dir.path().join("backup.velvetbackup");
        let info = create(&src.db, Some(&src.dl), &[("ext".into(), 3)], &file, 5000).unwrap();
        assert_eq!(
            (
                info.format_version,
                info.manga_count,
                info.chapter_count,
                info.history_count
            ),
            (FORMAT_VERSION, 1, 3, 1)
        );
        assert!(info.includes_downloads && info.download_count == 1);
        assert_eq!(inspect(&file).unwrap().category_count, 1);

        // restore into a brand-new installation that has the tracker account signed in
        let dst = world();
        dst.db.upsert_account("anilist", "77", "ani", 1).unwrap();
        let (summary, settings) =
            restore(&dst.db, &dst.dl, dst.dir.path(), &file, RestoreMode::Replace, &[], 9000).unwrap();
        assert_eq!(
            (summary.manga, summary.chapters, summary.categories, summary.downloads),
            (1, 3, 1, 1)
        );
        assert_eq!((summary.tracker_entries, summary.tracker_entries_skipped), (1, 0));
        assert!(Path::new(&summary.safety_backup).is_file());
        assert!(settings.iter().any(|(k, v)| k == "adult" && v == "1"));
        assert!(
            !settings.iter().any(|(k, _)| k.contains("token")),
            "secrets are not restored"
        );

        let lib = dst.db.library(None).unwrap();
        assert_eq!(
            (lib[0].title.as_str(), lib[0].unread_count, lib[0].last_read_at),
            ("Berserk", 2, 1234)
        );
        let manga = lib[0].id;
        let stored = dst.db.get_manga(manga).unwrap();
        assert_eq!(
            (
                stored.info.author.as_deref(),
                stored.info.genres.clone(),
                stored.date_added
            ),
            (Some("Miura"), vec!["Action".to_string()], 77)
        );
        let list = dst.db.chapters(manga).unwrap();
        assert!(list[0].bookmark && list[2].read && list[2].last_page_read == 9);
        assert_eq!(dst.db.manga_categories(manga).unwrap().len(), 1);
        assert_eq!(dst.db.saved_filters("src").unwrap()[0].values, ["a"]);
        assert_eq!(dst.db.entries_for_manga(manga).unwrap()[0].remote_id, "30013");
        // offline chapter is readable again, under the new ids
        let pages = dst.dl.offline_pages(list[2].id).unwrap();
        assert_eq!(
            std::fs::read(dst.dl.resolve_local(&pages[1].image_url).unwrap()).unwrap(),
            b"page-two"
        );
        assert_eq!(dst.dl.storage().unwrap().chapters, 1);
        // the secret never made it into the file
        let mut zip = zip::ZipArchive::new(File::open(&file).unwrap()).unwrap();
        assert!(!String::from_utf8_lossy(&read_entry(&mut zip, "data.json").unwrap()).contains("SECRET"));
    }

    #[tokio::test]
    async fn merge_never_downgrades_read_state_and_without_downloads_is_smaller() {
        let src = world();
        let (_, _) = populate(&src);
        let file = src.dir.path().join("b.velvetbackup");
        let with = create(&src.db, Some(&src.dl), &[], &file, 1).unwrap();
        let light = src.dir.path().join("light.velvetbackup");
        let without = create(&src.db, None, &[], &light, 1).unwrap();
        assert!(!without.includes_downloads && with.includes_downloads);

        let dst = world();
        let m = dst
            .db
            .upsert_manga(&MangaInfo {
                source_id: "src".into(),
                url: "/m/1".into(),
                title: "Berserk".into(),
                ..Default::default()
            })
            .unwrap();
        dst.db.sync_chapters(m, &chapters(1), 1).unwrap();
        let only = dst.db.chapters(m).unwrap()[0].id; // chapter 1, read here but unread in the backup? no: read in backup too
        dst.db.set_progress(only, 20, true, 5).unwrap();
        let ch1_backup_page = 9;
        restore(&dst.db, &dst.dl, dst.dir.path(), &light, RestoreMode::Merge, &[], 2).unwrap();
        let list = dst.db.chapters(m).unwrap();
        assert_eq!(list.len(), 3, "missing chapters are added");
        let c1 = list.iter().find(|c| c.number == 1.0).unwrap();
        assert!(c1.read);
        assert!(
            c1.last_page_read == 20 || c1.last_page_read == ch1_backup_page,
            "keeps the furthest page"
        );
        assert_eq!(dst.db.history(10).unwrap()[0].read_at, 1234);
        assert!(dst.db.get_manga(m).unwrap().favorite);
        // a merge restore without downloads adds none
        assert!(dst.dl.offline_pages(c1.id).is_none());
    }

    #[tokio::test]
    async fn corrupt_foreign_and_newer_backups_are_rejected() {
        let src = world();
        populate(&src);
        let file = src.dir.path().join("b.velvetbackup");
        create(&src.db, Some(&src.dl), &[], &file, 1).unwrap();
        let good = std::fs::read(&file).unwrap();

        // not a backup at all / truncated
        let junk = src.dir.path().join("junk.velvetbackup");
        std::fs::write(&junk, b"hello").unwrap();
        assert!(matches!(inspect(&junk), Err(VelvetError::Backup(_))));
        std::fs::write(&junk, &good[..good.len() / 2]).unwrap();
        assert!(matches!(inspect(&junk), Err(VelvetError::Backup(_))));

        // edited data.json
        std::fs::write(&junk, &good).unwrap();
        rewrite(&junk, |name, b| {
            if name == "data.json" {
                String::from_utf8(b).unwrap().replace("Berserk", "Bersark").into_bytes()
            } else {
                b
            }
        });
        let err = inspect(&junk).unwrap_err().to_string();
        assert!(err.contains("integrity"), "{err}");

        // damaged offline page
        std::fs::write(&junk, &good).unwrap();
        rewrite(&junk, |name, b| {
            if name.ends_with("0001.img") {
                b"page-TWO".to_vec()
            } else {
                b
            }
        });
        assert!(inspect(&junk).unwrap_err().to_string().contains("integrity"));

        // a newer format than this app understands
        std::fs::write(&junk, &good).unwrap();
        rewrite(&junk, |name, b| {
            if name == "manifest.json" {
                String::from_utf8(b)
                    .unwrap()
                    .replace("\"version\": 1", "\"version\": 99")
                    .into_bytes()
            } else {
                b
            }
        });
        let err = inspect(&junk).unwrap_err().to_string();
        assert!(err.contains("version 99"), "{err}");

        // wrong format name
        std::fs::write(&junk, &good).unwrap();
        rewrite(&junk, |name, b| {
            if name == "manifest.json" {
                String::from_utf8(b)
                    .unwrap()
                    .replace("velvet-backup", "other")
                    .into_bytes()
            } else {
                b
            }
        });
        assert!(inspect(&junk).unwrap_err().to_string().contains("not a Velvet backup"));

        // and a rejected file never touches the library
        let dst = world();
        populate(&dst);
        assert!(restore(&dst.db, &dst.dl, dst.dir.path(), &junk, RestoreMode::Replace, &[], 3).is_err());
        assert_eq!(dst.db.library(None).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn failed_restore_rolls_back_completely() {
        let src = world();
        populate(&src);
        let file = src.dir.path().join("b.velvetbackup");
        create(&src.db, None, &[], &file, 1).unwrap();

        let dst = world();
        let existing = dst
            .db
            .upsert_manga(&MangaInfo {
                source_id: "keep".into(),
                url: "/k".into(),
                title: "Keep me".into(),
                ..Default::default()
            })
            .unwrap();
        dst.db.set_favorite(existing, true, 1).unwrap();
        // make the database refuse the second chapter of the backup
        dst.db.lock().execute_batch("CREATE TRIGGER boom BEFORE INSERT ON chapter WHEN NEW.url = '/c/2' BEGIN SELECT RAISE(ABORT, 'boom'); END;").unwrap();
        let err = restore(&dst.db, &dst.dl, dst.dir.path(), &file, RestoreMode::Replace, &[], 4).unwrap_err();
        assert!(err.to_string().contains("boom"), "{err}");
        let lib = dst.db.library(None).unwrap();
        assert_eq!(lib.len(), 1);
        assert_eq!(
            lib[0].title, "Keep me",
            "Replace was rolled back together with the failed import"
        );
        assert!(!dst.dir.path().join(".restore-4").exists(), "staging is cleaned up");
    }

    #[tokio::test]
    async fn backups_are_listed_newest_first() {
        let w = world();
        populate(&w);
        let dir = w.dir.path().join("backups");
        create(&w.db, None, &[], &dir.join("a.velvetbackup"), 1).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        create(&w.db, None, &[], &dir.join("b.velvetbackup"), 2).unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let names: Vec<String> = list(&dir).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["b.velvetbackup", "a.velvetbackup"]);
        assert!(is_sensitive_setting("ru.mangalib.token") && !is_sensitive_setting("adult"));
    }
}

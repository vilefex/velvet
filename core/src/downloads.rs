//! Offline downloads.
//!
//! Chapters are downloaded page by page into `<data_dir>/downloads/<manga_id>/<chapter_id>/NNNN.img`
//! - a directory that is **separate from the image cache** (which may be cleared at any time) and
//!   lives in the persistent data directory, so downloaded chapters survive restarts and cache clearing.
//!
//! A queue persisted in SQLite (`download` table) drives one worker that downloads one chapter at a
//! time, several pages in parallel. Pages already on disk are never fetched again, which makes
//! pause / resume / retry cheap. A chapter is complete when `meta.json` has been written after the
//! last page. The reader asks [`DownloadManager::offline_pages`] first and only goes online when a
//! chapter is not (completely) on disk.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

use crate::db::Database;
use crate::error::{Result, VelvetError};
use crate::models::PageInfo;
use crate::net::HttpClient;
use crate::source::extensions::ExtensionManager;

const PAGE_CONCURRENCY: usize = 4;
const PAGE_ATTEMPTS: u32 = 3;
/// Prefix of the image URLs handed to the reader for downloaded pages.
pub const FILE_SCHEME: &str = "file://";
/// Sub-directory (of the downloads directory) with one stored cover per title.
const COVERS_DIR: &str = "covers";
/// Message of a download that failed because the device was offline (retried automatically
/// when the connection returns).
pub const OFFLINE_ERROR: &str = "No connection to the source. It will be retried when you are online.";
/// Message of a download that stopped because the disk is full.
pub const STORAGE_FULL_ERROR: &str = "Not enough free storage on this device. Free some space and resume.";

fn is_storage_full(e: &VelvetError) -> bool {
    match e {
        VelvetError::Io(m) => {
            let m = m.to_lowercase();
            m.contains("no space left") || m.contains("os error 28") || m.contains("quota") || m.contains("disk full")
        }
        _ => false,
    }
}

/// Turns a failure into the text shown on the chapter (`Failed: ...`).
fn explain(e: &VelvetError) -> String {
    if is_storage_full(e) {
        return STORAGE_FULL_ERROR.to_string();
    }
    match e {
        VelvetError::Network(m) if m.contains("HTTP 404") || m.contains("HTTP 410") => {
            format!("A page is no longer available on the source ({m})")
        }
        VelvetError::Network(m) if m.contains("HTTP ") => format!("The source answered with an error ({m})"),
        VelvetError::Network(_) => OFFLINE_ERROR.to_string(),
        other => other.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DownloadState {
    Queued,
    Downloading,
    Paused,
    Failed,
    Completed,
}

impl DownloadState {
    pub fn to_i64(self) -> i64 {
        match self {
            DownloadState::Queued => 0,
            DownloadState::Downloading => 1,
            DownloadState::Paused => 2,
            DownloadState::Failed => 3,
            DownloadState::Completed => 4,
        }
    }
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => DownloadState::Downloading,
            2 => DownloadState::Paused,
            3 => DownloadState::Failed,
            4 => DownloadState::Completed,
            _ => DownloadState::Queued,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DownloadItem {
    pub chapter_id: i64,
    pub manga_id: i64,
    pub manga_title: String,
    pub chapter_name: String,
    pub chapter_number: f64,
    pub state: DownloadState,
    pub pages_total: u32,
    pub pages_done: u32,
    pub bytes: u64,
    pub error: Option<String>,
    pub scanlator: Option<String>,
    pub date_upload: i64,
    pub read: bool,
}

/// One card of the Downloads library: a title (of one specific source) with offline chapters
/// or downloads in progress. Grouping is by the stored title row (`source_id` + url), so two
/// editions that merely share a name are never merged.
#[derive(Debug, Clone, uniffi::Record)]
pub struct DownloadedManga {
    pub manga_id: i64,
    pub title: String,
    pub source_id: String,
    /// Name of the extension, or its id when the extension was removed (reading keeps working).
    pub source_name: String,
    /// `file://` URL of the cover stored next to the downloads (independent of the image cache);
    /// the remote URL only until the stored copy exists.
    pub cover_url: Option<String>,
    pub chapters_downloaded: u32,
    /// Queued, downloading or paused.
    pub chapters_active: u32,
    pub chapters_failed: u32,
    pub bytes: u64,
    pub last_downloaded_at: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MangaStorage {
    pub manga_id: i64,
    pub manga_title: String,
    pub chapters: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DownloadStorage {
    pub total_bytes: u64,
    pub chapters: u32,
    pub manga: Vec<MangaStorage>,
}

#[derive(Serialize, Deserialize)]
struct Meta {
    version: u32,
    pages: u32,
    bytes: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stop {
    Run,
    Pause,
    Cancel,
}

enum Outcome {
    Done,
    Stopped(Stop),
}

struct Active {
    chapter_id: i64,
    tx: watch::Sender<Stop>,
}

#[derive(Default)]
struct Control {
    running: bool,
    active: Option<Active>,
}

pub struct DownloadManager {
    db: Arc<Database>,
    extensions: Arc<ExtensionManager>,
    http: Arc<HttpClient>,
    dir: PathBuf,
    handle: tokio::runtime::Handle,
    control: Mutex<Control>,
}

fn page_name(index: usize) -> String {
    format!("{index:04}.img")
}

fn dir_size(path: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(path) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

async fn stopped(rx: &mut watch::Receiver<Stop>) -> Stop {
    loop {
        let current = *rx.borrow();
        if current != Stop::Run {
            return current;
        }
        if rx.changed().await.is_err() {
            return Stop::Cancel;
        }
    }
}

impl DownloadManager {
    pub fn new(
        db: Arc<Database>,
        extensions: Arc<ExtensionManager>,
        http: Arc<HttpClient>,
        dir: PathBuf,
        handle: tokio::runtime::Handle,
    ) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&dir)?;
        // Whatever was running when the app died is simply queued again.
        db.requeue_interrupted_downloads()?;
        let manager = Arc::new(Self {
            db,
            extensions,
            http,
            dir,
            handle,
            control: Mutex::new(Control::default()),
        });
        manager.gc();
        // Titles downloaded before covers were stored get theirs now (best effort, needs a network).
        let this = manager.clone();
        manager.handle.spawn(async move {
            for id in this.db.download_manga_ids().unwrap_or_default() {
                let _ = tokio::time::timeout(Duration::from_secs(20), this.ensure_cover(id)).await;
            }
        });
        Ok(manager)
    }

    fn covers_dir(&self) -> PathBuf {
        self.dir.join(COVERS_DIR)
    }

    /// Where the cover of a title is kept for as long as it has downloads.
    pub fn cover_path(&self, manga_id: i64) -> PathBuf {
        self.covers_dir().join(format!("{manga_id}.img"))
    }

    /// Stores the cover of a title next to its downloads (the image cache may be cleared at any time).
    async fn ensure_cover(&self, manga_id: i64) {
        let dest = self.cover_path(manga_id);
        if std::fs::metadata(&dest).map(|m| m.len() > 0).unwrap_or(false) {
            return;
        }
        let Ok(manga) = self.db.get_manga(manga_id) else {
            return;
        };
        let Some(url) = manga.info.cover_url.filter(|u| u.starts_with("http")) else {
            return;
        };
        let referer = self
            .extensions
            .get(&manga.info.source_id)
            .ok()
            .map(|s| s.info().base_url);
        if std::fs::create_dir_all(self.covers_dir()).is_err() {
            return;
        }
        if self.http.download(&url, referer.as_deref(), &dest).await.is_err() {
            let _ = std::fs::remove_file(&dest);
        }
    }

    /// The Downloads library: every title with offline chapters or downloads in progress.
    pub fn library(&self) -> Result<Vec<DownloadedManga>> {
        let names: std::collections::HashMap<String, String> =
            self.extensions.list().into_iter().map(|s| (s.id, s.name)).collect();
        let mut list = self.db.downloaded_manga()?;
        for m in &mut list {
            m.source_name = names.get(&m.source_id).cloned().unwrap_or_else(|| m.source_id.clone());
            let cover = self.cover_path(m.manga_id);
            if cover.is_file() {
                m.cover_url = Some(format!("{FILE_SCHEME}{}", cover.to_string_lossy()));
            }
        }
        Ok(list)
    }

    /// Every download (any state) of one title in the order of its chapter list (newest first).
    pub fn manga_downloads(&self, manga_id: i64) -> Result<Vec<DownloadItem>> {
        self.db.downloads_of_manga(manga_id)
    }

    /// Re-queues the downloads that failed only because the device was offline.
    pub fn retry_offline_failures(self: &Arc<Self>) -> Result<u32> {
        let n = self.db.requeue_offline_failures()?;
        if n > 0 {
            self.resume_queue();
        }
        Ok(n)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn chapter_dir(&self, manga_id: i64, chapter_id: i64) -> PathBuf {
        self.dir.join(manga_id.to_string()).join(chapter_id.to_string())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(|p| p.into_inner())
    }

    // ------------------------------------------------------------------ queue API

    /// Adds chapters to the queue (completed ones are skipped, failed / paused ones are re-queued).
    pub fn enqueue(self: &Arc<Self>, chapter_ids: &[i64], now: i64) -> Result<u32> {
        let mut added = 0;
        for id in chapter_ids {
            if self.db.enqueue_download(*id, now)? {
                added += 1;
            }
        }
        self.resume_queue();
        Ok(added)
    }

    /// Starts (or continues) processing the queue.
    pub fn resume_queue(self: &Arc<Self>) {
        let mut c = self.lock();
        if c.running {
            return;
        }
        c.running = true;
        let this = self.clone();
        self.handle.spawn(async move { this.worker().await });
    }

    fn signal(&self, chapter_id: i64, stop: Stop) {
        if let Some(active) = &self.lock().active {
            if active.chapter_id == chapter_id {
                let _ = active.tx.send(stop);
            }
        }
    }

    pub fn pause(&self, chapter_id: i64) -> Result<()> {
        self.db.pause_download(chapter_id)?;
        self.signal(chapter_id, Stop::Pause);
        Ok(())
    }

    pub fn pause_all(&self) -> Result<()> {
        let active = self.lock().active.as_ref().map(|a| a.chapter_id);
        self.db.pause_all_downloads()?;
        if let Some(id) = active {
            self.signal(id, Stop::Pause);
        }
        Ok(())
    }

    pub fn resume(self: &Arc<Self>, chapter_id: i64) -> Result<()> {
        self.db
            .requeue_download(Some(chapter_id), &[DownloadState::Paused, DownloadState::Failed])?;
        self.resume_queue();
        Ok(())
    }

    pub fn resume_all(self: &Arc<Self>) -> Result<()> {
        self.db.requeue_download(None, &[DownloadState::Paused])?;
        self.resume_queue();
        Ok(())
    }

    /// Re-queues every failed chapter.
    pub fn retry_failed(self: &Arc<Self>) -> Result<u32> {
        let n = self.db.requeue_download(None, &[DownloadState::Failed])?;
        self.resume_queue();
        Ok(n)
    }

    /// Stops and removes a queued / running download together with its partial files.
    pub fn cancel(&self, chapter_id: i64) -> Result<()> {
        self.delete_chapter(chapter_id)
    }

    /// Removes a download (or a finished chapter) and its files.
    pub fn delete_chapter(&self, chapter_id: i64) -> Result<()> {
        let manga_id = self.db.download_manga(chapter_id)?;
        self.db.delete_download_row(chapter_id)?;
        self.signal(chapter_id, Stop::Cancel);
        if let Some(manga_id) = manga_id {
            let dir = self.chapter_dir(manga_id, chapter_id);
            let _ = std::fs::remove_dir_all(&dir);
            // removing the last chapter removes the (now empty) manga directory and the cover too
            let _ = std::fs::remove_dir(self.dir.join(manga_id.to_string()));
            if self
                .db
                .download_chapters_of(manga_id)
                .map(|c| c.is_empty())
                .unwrap_or(false)
            {
                let _ = std::fs::remove_file(self.cover_path(manga_id));
            }
        }
        Ok(())
    }

    pub fn delete_manga(&self, manga_id: i64) -> Result<()> {
        for id in self.db.download_chapters_of(manga_id)? {
            self.delete_chapter(id)?;
        }
        let _ = std::fs::remove_dir_all(self.dir.join(manga_id.to_string()));
        let _ = std::fs::remove_file(self.cover_path(manga_id));
        Ok(())
    }

    pub fn delete_all(&self) -> Result<()> {
        for id in self.db.all_download_chapters()? {
            self.delete_chapter(id)?;
        }
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        Ok(())
    }

    /// Deletes completed downloads of chapters that were read. Returns how many were removed.
    pub fn delete_read(&self) -> Result<u32> {
        let ids = self.db.read_completed_downloads()?;
        for id in &ids {
            self.delete_chapter(*id)?;
        }
        Ok(ids.len() as u32)
    }

    pub fn list(&self) -> Result<Vec<DownloadItem>> {
        self.db.list_downloads()
    }

    pub fn is_downloaded(&self, chapter_id: i64) -> bool {
        self.offline_pages(chapter_id).is_some()
    }

    /// Disk usage per title, measured on disk (the source of truth).
    pub fn storage(&self) -> Result<DownloadStorage> {
        let mut by_manga: Vec<MangaStorage> = Vec::new();
        let mut total = 0;
        let mut chapters = 0;
        for item in self
            .db
            .list_downloads()?
            .into_iter()
            .filter(|i| i.state == DownloadState::Completed)
        {
            let bytes = dir_size(&self.chapter_dir(item.manga_id, item.chapter_id));
            total += bytes;
            chapters += 1;
            match by_manga.iter_mut().find(|m| m.manga_id == item.manga_id) {
                Some(m) => {
                    m.chapters += 1;
                    m.bytes += bytes;
                }
                None => by_manga.push(MangaStorage {
                    manga_id: item.manga_id,
                    manga_title: item.manga_title,
                    chapters: 1,
                    bytes,
                }),
            }
        }
        by_manga.sort_by_key(|m| std::cmp::Reverse(m.bytes));
        Ok(DownloadStorage {
            total_bytes: total,
            chapters,
            manga: by_manga,
        })
    }

    /// Removes directories that belong to no download (deleted chapters / titles, aborted runs).
    pub fn gc(&self) {
        let Ok(known) = self.db.download_locations() else {
            return;
        };
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for manga_dir in rd.flatten() {
            let Some(manga_id) = manga_dir.file_name().to_str().and_then(|n| n.parse::<i64>().ok()) else {
                continue;
            };
            let Ok(chapters) = std::fs::read_dir(manga_dir.path()) else {
                continue;
            };
            for chapter_dir in chapters.flatten() {
                let chapter_id = chapter_dir.file_name().to_str().and_then(|n| n.parse::<i64>().ok());
                if !chapter_id.is_some_and(|c| known.contains(&(manga_id, c))) {
                    let _ = std::fs::remove_dir_all(chapter_dir.path());
                }
            }
            let _ = std::fs::remove_dir(manga_dir.path());
        }
        // covers of titles that have no download any more
        let with_downloads: std::collections::HashSet<i64> = known.iter().map(|k| k.0).collect();
        if let Ok(rd) = std::fs::read_dir(self.covers_dir()) {
            for cover in rd.flatten() {
                let id = cover
                    .path()
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.parse::<i64>().ok());
                if !id.is_some_and(|i| with_downloads.contains(&i)) {
                    let _ = std::fs::remove_file(cover.path());
                }
            }
        }
    }

    // --------------------------------------------------------------- offline reading

    /// The pages of a completely downloaded chapter as `file://` URLs; `None` when the chapter is
    /// not (or no longer completely) on disk.
    pub fn offline_pages(&self, chapter_id: i64) -> Option<Vec<PageInfo>> {
        let row = self.db.download_row(chapter_id).ok()??;
        if row.0 != DownloadState::Completed {
            return None;
        }
        let dir = self.chapter_dir(row.1, chapter_id);
        let meta: Option<Meta> = std::fs::read(dir.join("meta.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let pages: Vec<PageInfo> = (0..meta.map(|m| m.pages).unwrap_or(0) as usize)
            .map(|i| PageInfo {
                index: i as u32,
                image_url: format!("{FILE_SCHEME}{}", dir.join(page_name(i)).to_string_lossy()),
            })
            .collect();
        if pages.is_empty()
            || !pages
                .iter()
                .all(|p| Path::new(&p.image_url[FILE_SCHEME.len()..]).is_file())
        {
            // files vanished (restore of a backup without downloads, manual deletion)
            let _ = self
                .db
                .set_download_state(chapter_id, DownloadState::Failed, Some("downloaded files are missing"));
            return None;
        }
        Some(pages)
    }

    /// Resolves a `file://` page URL, refusing anything outside the downloads directory.
    pub fn resolve_local(&self, url: &str) -> Result<String> {
        let raw = url.strip_prefix(FILE_SCHEME).unwrap_or(url);
        let path = Path::new(raw)
            .canonicalize()
            .map_err(|_| VelvetError::NotFound(format!("offline page {raw}")))?;
        let root = self.dir.canonicalize()?;
        if !path.starts_with(&root) || !path.is_file() {
            return Err(VelvetError::NotFound("offline page".into()));
        }
        Ok(path.to_string_lossy().into_owned())
    }

    /// Completed chapters that have all their files, for backups: `(manga_id, chapter_id, dir)`.
    pub fn completed_dirs(&self) -> Result<Vec<(i64, i64, PathBuf)>> {
        let mut out = Vec::new();
        for item in self
            .db
            .list_downloads()?
            .into_iter()
            .filter(|i| i.state == DownloadState::Completed)
        {
            if self.offline_pages(item.chapter_id).is_some() {
                out.push((
                    item.manga_id,
                    item.chapter_id,
                    self.chapter_dir(item.manga_id, item.chapter_id),
                ));
            }
        }
        Ok(out)
    }

    /// Registers a chapter restored from a backup whose files are already in place.
    pub fn adopt_restored(&self, manga_id: i64, chapter_id: i64, pages: u32, bytes: u64, now: i64) -> Result<()> {
        self.db
            .insert_completed_download(chapter_id, manga_id, pages, bytes, now)
    }

    pub fn staging_dir_for(&self, manga_id: i64, chapter_id: i64) -> PathBuf {
        self.chapter_dir(manga_id, chapter_id)
    }

    // ---------------------------------------------------------------------- worker

    async fn worker(self: Arc<Self>) {
        loop {
            let next = {
                let mut c = self.lock();
                match self.db.next_queued_download() {
                    Ok(Some(id)) => {
                        let (tx, rx) = watch::channel(Stop::Run);
                        c.active = Some(Active { chapter_id: id, tx });
                        Some((id, rx))
                    }
                    _ => {
                        c.running = false;
                        c.active = None;
                        None
                    }
                }
            };
            let Some((id, rx)) = next else {
                return;
            };
            // The user may have paused / cancelled it a moment ago.
            if !self.db.begin_download(id).unwrap_or(false) {
                self.lock().active = None;
                continue;
            }
            let result = self.download_chapter(id, rx).await;
            self.lock().active = None;
            let _ = match result {
                Ok(Outcome::Done) => self.db.finish_download(id, DownloadState::Completed, None),
                Ok(Outcome::Stopped(Stop::Pause)) => self.db.finish_download(id, DownloadState::Paused, None),
                Ok(Outcome::Stopped(_)) => Ok(()),
                Err(e) => {
                    let failed = self.db.finish_download(id, DownloadState::Failed, Some(&explain(&e)));
                    if is_storage_full(&e) {
                        // every further chapter would fail the same way: hold the queue
                        let _ = self.db.pause_all_downloads();
                    }
                    failed
                }
            };
        }
    }

    async fn download_chapter(&self, id: i64, mut stop: watch::Receiver<Stop>) -> Result<Outcome> {
        let chapter = self.db.get_chapter(id)?;
        let manga = self.db.get_manga(chapter.manga_id)?;
        let source = self.extensions.get(&manga.info.source_id)?;
        let pages = tokio::select! {
            res = source.pages(&chapter.url) => res?,
            s = stopped(&mut stop) => return Ok(Outcome::Stopped(s)),
        };
        if pages.is_empty() {
            return Err(VelvetError::NotFound("this chapter has no pages".into()));
        }
        let dir = self.chapter_dir(chapter.manga_id, id);
        std::fs::create_dir_all(&dir)?;
        let _ = std::fs::remove_file(dir.join("meta.json"));
        let _ = tokio::time::timeout(Duration::from_secs(20), self.ensure_cover(chapter.manga_id)).await;
        let referer = Some(source.info().base_url);
        let total = pages.len() as u32;
        let mut done = 0u32;
        let mut bytes = 0u64;
        let gate = Arc::new(Semaphore::new(PAGE_CONCURRENCY));
        let mut tasks: JoinSet<Result<u64>> = JoinSet::new();
        for (i, page) in pages.iter().enumerate() {
            let dest = dir.join(page_name(i));
            match std::fs::metadata(&dest) {
                // already on disk: never fetched again (an empty file is a leftover, not a page)
                Ok(meta) if meta.len() > 0 => {
                    done += 1;
                    bytes += meta.len();
                    continue;
                }
                Ok(_) => {
                    let _ = std::fs::remove_file(&dest);
                }
                Err(_) => {}
            }
            let (http, gate, url, referer) = (self.http.clone(), gate.clone(), page.image_url.clone(), referer.clone());
            tasks.spawn(async move {
                let _permit = gate.acquire_owned().await.map_err(|e| VelvetError::Io(e.to_string()))?;
                let mut attempt = 0;
                loop {
                    attempt += 1;
                    match http.download(&url, referer.as_deref(), &dest).await {
                        Ok(()) => return Ok(std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0)),
                        Err(e) if attempt < PAGE_ATTEMPTS && !matches!(e, VelvetError::Io(_)) => {
                            tokio::time::sleep(Duration::from_millis(400 * u64::from(attempt))).await;
                        }
                        Err(e) => return Err(e),
                    }
                }
            });
        }
        self.db.set_download_progress(id, total, done, bytes)?;
        loop {
            tokio::select! {
                s = stopped(&mut stop) => {
                    tasks.abort_all();
                    while tasks.join_next().await.is_some() {}
                    if s == Stop::Cancel {
                        let _ = std::fs::remove_dir_all(&dir);
                    }
                    return Ok(Outcome::Stopped(s));
                }
                next = tasks.join_next() => match next {
                    None => break,
                    Some(Ok(Ok(len))) => {
                        done += 1;
                        bytes += len;
                        self.db.set_download_progress(id, total, done, bytes)?;
                    }
                    Some(Ok(Err(e))) => {
                        tasks.abort_all();
                        while tasks.join_next().await.is_some() {}
                        return Err(e);
                    }
                    Some(Err(e)) => {
                        tasks.abort_all();
                        while tasks.join_next().await.is_some() {}
                        return Err(VelvetError::Network(format!("download task failed: {e}")));
                    }
                }
            }
        }
        if (0..pages.len()).any(|i| !dir.join(page_name(i)).is_file()) {
            return Err(VelvetError::Io("some pages are missing after download".into()));
        }
        let meta = Meta {
            version: 1,
            pages: total,
            bytes,
        };
        let tmp = dir.join("meta.json.part");
        std::fs::write(&tmp, serde_json::to_vec(&meta)?)?;
        std::fs::rename(&tmp, dir.join("meta.json"))?;
        Ok(Outcome::Done)
    }
}

// ------------------------------------------------------------------------ SQLite

impl Database {
    /// Queues a chapter. `false` when it is already downloaded (or does not exist).
    pub fn enqueue_download(&self, chapter_id: i64, now: i64) -> Result<bool> {
        let conn = self.lock();
        let Some(manga_id) = conn
            .query_row("SELECT manga_id FROM chapter WHERE id = ?1", params![chapter_id], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
        else {
            return Err(VelvetError::NotFound(format!("chapter {chapter_id}")));
        };
        let existing: Option<i64> = conn
            .query_row(
                "SELECT state FROM download WHERE chapter_id = ?1",
                params![chapter_id],
                |r| r.get(0),
            )
            .optional()?;
        match existing.map(DownloadState::from_i64) {
            Some(DownloadState::Completed) => return Ok(false),
            Some(_) => {
                conn.execute(
                    "UPDATE download SET state = CASE WHEN state IN (2, 3) THEN 0 ELSE state END,
                        error = NULL, updated_at = ?2 WHERE chapter_id = ?1",
                    params![chapter_id, now],
                )?;
            }
            None => {
                conn.execute(
                    "INSERT INTO download (chapter_id, manga_id, state, position, created_at, updated_at)
                     VALUES (?1, ?2, 0, (SELECT COALESCE(MAX(position), 0) + 1 FROM download), ?3, ?3)",
                    params![chapter_id, manga_id, now],
                )?;
            }
        }
        Ok(true)
    }

    pub fn requeue_interrupted_downloads(&self) -> Result<()> {
        self.lock()
            .execute("UPDATE download SET state = 0 WHERE state = 1", [])?;
        Ok(())
    }

    pub fn next_queued_download(&self) -> Result<Option<i64>> {
        Ok(self
            .lock()
            .query_row(
                "SELECT chapter_id FROM download WHERE state = 0 ORDER BY position, chapter_id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Queued → Downloading; `false` when the user changed the state in the meantime.
    pub fn begin_download(&self, id: i64) -> Result<bool> {
        Ok(self.lock().execute(
            "UPDATE download SET state = 1, error = NULL WHERE chapter_id = ?1 AND state = 0",
            params![id],
        )? > 0)
    }

    /// Downloading → `state`; ignored when the user already moved the download elsewhere.
    pub fn finish_download(&self, id: i64, state: DownloadState, error: Option<&str>) -> Result<()> {
        self.lock().execute(
            "UPDATE download SET state = ?2, error = ?3,
                completed_at = CASE WHEN ?2 = 4 THEN CAST(strftime('%s', 'now') AS INTEGER) * 1000 ELSE completed_at END
             WHERE chapter_id = ?1 AND state = 1",
            params![id, state.to_i64(), error],
        )?;
        Ok(())
    }

    pub fn set_download_state(&self, id: i64, state: DownloadState, error: Option<&str>) -> Result<()> {
        self.lock().execute(
            "UPDATE download SET state = ?2, error = ?3 WHERE chapter_id = ?1",
            params![id, state.to_i64(), error],
        )?;
        Ok(())
    }

    pub fn set_download_progress(&self, id: i64, total: u32, done: u32, bytes: u64) -> Result<()> {
        self.lock().execute(
            "UPDATE download SET pages_total = ?2, pages_done = ?3, bytes = ?4 WHERE chapter_id = ?1",
            params![id, total, done, bytes as i64],
        )?;
        Ok(())
    }

    pub fn pause_download(&self, id: i64) -> Result<()> {
        self.lock().execute(
            "UPDATE download SET state = 2 WHERE chapter_id = ?1 AND state IN (0, 1)",
            params![id],
        )?;
        Ok(())
    }

    pub fn pause_all_downloads(&self) -> Result<()> {
        self.lock()
            .execute("UPDATE download SET state = 2 WHERE state IN (0, 1)", [])?;
        Ok(())
    }

    pub fn requeue_download(&self, id: Option<i64>, from: &[DownloadState]) -> Result<u32> {
        let states: Vec<String> = from.iter().map(|s| s.to_i64().to_string()).collect();
        let sql = format!(
            "UPDATE download SET state = 0, error = NULL WHERE (?1 IS NULL OR chapter_id = ?1) AND state IN ({})",
            states.join(",")
        );
        Ok(self.lock().execute(&sql, params![id])? as u32)
    }

    pub fn download_manga(&self, chapter_id: i64) -> Result<Option<i64>> {
        Ok(self
            .lock()
            .query_row(
                "SELECT manga_id FROM download WHERE chapter_id = ?1",
                params![chapter_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn download_row(&self, chapter_id: i64) -> Result<Option<(DownloadState, i64)>> {
        Ok(self
            .lock()
            .query_row(
                "SELECT state, manga_id FROM download WHERE chapter_id = ?1",
                params![chapter_id],
                |r| Ok((DownloadState::from_i64(r.get(0)?), r.get(1)?)),
            )
            .optional()?)
    }

    pub fn delete_download_row(&self, chapter_id: i64) -> Result<()> {
        self.lock()
            .execute("DELETE FROM download WHERE chapter_id = ?1", params![chapter_id])?;
        Ok(())
    }

    pub fn download_chapters_of(&self, manga_id: i64) -> Result<Vec<i64>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT chapter_id FROM download WHERE manga_id = ?1")?;
        let rows = stmt
            .query_map(params![manga_id], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(rows)
    }

    pub fn all_download_chapters(&self) -> Result<Vec<i64>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT chapter_id FROM download")?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(rows)
    }

    pub fn download_locations(&self) -> Result<Vec<(i64, i64)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT manga_id, chapter_id FROM download")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn read_completed_downloads(&self) -> Result<Vec<i64>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT d.chapter_id FROM download d JOIN chapter c ON c.id = d.chapter_id WHERE d.state = 4 AND c.read = 1",
        )?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(rows)
    }

    pub fn insert_completed_download(
        &self,
        chapter_id: i64,
        manga_id: i64,
        pages: u32,
        bytes: u64,
        now: i64,
    ) -> Result<()> {
        self.lock().execute(
            "INSERT INTO download (chapter_id, manga_id, state, position, pages_total, pages_done, bytes, created_at, updated_at, completed_at)
             VALUES (?1, ?2, 4, 0, ?3, ?3, ?4, ?5, ?5, ?5)
             ON CONFLICT (chapter_id) DO UPDATE SET state = 4, pages_total = ?3, pages_done = ?3, bytes = ?4, error = NULL",
            params![chapter_id, manga_id, pages, bytes as i64, now],
        )?;
        Ok(())
    }

    pub fn list_downloads(&self) -> Result<Vec<DownloadItem>> {
        self.query_downloads(
            "",
            "ORDER BY CASE d.state WHEN 1 THEN 0 WHEN 0 THEN 1 WHEN 2 THEN 2 WHEN 3 THEN 3 ELSE 4 END,
                      d.position, d.updated_at DESC, c.number DESC",
            params![],
        )
    }

    /// All downloads of a title in the order of its chapter list.
    pub fn downloads_of_manga(&self, manga_id: i64) -> Result<Vec<DownloadItem>> {
        self.query_downloads(
            "WHERE d.manga_id = ?1",
            "ORDER BY c.source_order ASC, c.id ASC",
            params![manga_id],
        )
    }

    fn query_downloads(&self, filter: &str, order: &str, args: impl rusqlite::Params) -> Result<Vec<DownloadItem>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT d.chapter_id, d.manga_id, m.title, c.name, c.number, d.state, d.pages_total, d.pages_done,
                    d.bytes, d.error, c.scanlator, c.date_upload, c.read
             FROM download d JOIN chapter c ON c.id = d.chapter_id JOIN manga m ON m.id = d.manga_id
             {filter} {order}"
        ))?;
        let rows = stmt
            .query_map(args, |r| {
                Ok(DownloadItem {
                    chapter_id: r.get(0)?,
                    manga_id: r.get(1)?,
                    manga_title: r.get(2)?,
                    chapter_name: r.get(3)?,
                    chapter_number: r.get(4)?,
                    state: DownloadState::from_i64(r.get(5)?),
                    pages_total: r.get::<_, i64>(6)? as u32,
                    pages_done: r.get::<_, i64>(7)? as u32,
                    bytes: r.get::<_, i64>(8)? as u64,
                    error: r.get(9)?,
                    scanlator: r.get(10)?,
                    date_upload: r.get(11)?,
                    read: r.get::<_, i64>(12)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// One row per stored title that has downloads (any state), by title.
    pub fn downloaded_manga(&self) -> Result<Vec<DownloadedManga>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT m.id, m.title, m.source_id, m.cover_url,
                    SUM(d.state = 4), SUM(d.state IN (0, 1, 2)), SUM(d.state = 3), SUM(d.bytes),
                    MAX(d.completed_at)
             FROM download d JOIN manga m ON m.id = d.manga_id
             GROUP BY m.id ORDER BY m.title COLLATE NOCASE, m.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let source_id: String = r.get(2)?;
                Ok(DownloadedManga {
                    manga_id: r.get(0)?,
                    title: r.get(1)?,
                    source_name: source_id.clone(),
                    source_id,
                    cover_url: r.get(3)?,
                    chapters_downloaded: r.get::<_, i64>(4)? as u32,
                    chapters_active: r.get::<_, i64>(5)? as u32,
                    chapters_failed: r.get::<_, i64>(6)? as u32,
                    bytes: r.get::<_, i64>(7)? as u64,
                    last_downloaded_at: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn download_manga_ids(&self) -> Result<Vec<i64>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT DISTINCT manga_id FROM download")?;
        let rows = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()?;
        Ok(rows)
    }

    /// Failed → queued for the downloads that failed because the device was offline.
    pub fn requeue_offline_failures(&self) -> Result<u32> {
        Ok(self.lock().execute(
            "UPDATE download SET state = 0, error = NULL WHERE state = 3 AND error = ?1",
            params![OFFLINE_ERROR],
        )? as u32)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::models::{ChapterInfo, MangaInfo};
    use crate::settings::Settings;
    use crate::testutil::{serve, MockResponse, MockServer};

    struct Fixture {
        mgr: Arc<DownloadManager>,
        db: Arc<Database>,
        dir: tempfile::TempDir,
        chapters: Vec<i64>,
        manga: i64,
    }

    async fn fixture(server: &MockServer) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open_in_memory().unwrap());
        let http = Arc::new(HttpClient::new(Duration::ZERO).unwrap());
        let ext = Arc::new(
            ExtensionManager::new(dir.path().join("ext"), http.clone(), Arc::new(Settings::default())).unwrap(),
        );
        let js = format!(
            "function pageList(url) {{ var n = url === '/c/1' ? 4 : 2; var out = [];
               for (var i = 1; i <= n; i++) out.push('{}/img' + url + '/' + i); return out; }}",
            server.base
        );
        ext.install(
            &serde_json::json!({"id": "off", "name": "Off", "lang": "en", "base_url": server.base, "kind": "js"})
                .to_string(),
            js.as_bytes(),
        )
        .unwrap();
        let manga = db
            .upsert_manga(&MangaInfo {
                source_id: "off".into(),
                url: "/m".into(),
                title: "Offline".into(),
                ..Default::default()
            })
            .unwrap();
        let mk = |n: u32| ChapterInfo {
            url: format!("/c/{n}"),
            name: format!("Ch {n}"),
            number: n as f64,
            scanlator: None,
            date_upload: 0,
            alt: false,
        };
        db.sync_chapters(manga, &[mk(2), mk(1)], 1).unwrap();
        let chapters = db.chapters(manga).unwrap().iter().map(|c| c.id).collect();
        let mgr = DownloadManager::new(
            db.clone(),
            ext,
            http,
            dir.path().join("downloads"),
            tokio::runtime::Handle::current(),
        )
        .unwrap();
        Fixture {
            mgr,
            db,
            dir,
            chapters,
            manga,
        }
    }

    async fn wait_for(mut cond: impl FnMut() -> bool) {
        for _ in 0..400 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("timed out");
    }

    fn state(fx: &Fixture, id: i64) -> DownloadState {
        fx.mgr
            .list()
            .unwrap()
            .into_iter()
            .find(|i| i.chapter_id == id)
            .map(|i| i.state)
            .unwrap_or(DownloadState::Queued)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn downloads_chapters_for_offline_reading_and_survive_a_restart() {
        let server = serve(|r| MockResponse::status(200, &format!("IMG{}", r.path))).await;
        let fx = fixture(&server).await;
        let ch1 = *fx.chapters.last().unwrap(); // chapter number 1: 4 pages
        assert!(fx.mgr.offline_pages(ch1).is_none());
        assert_eq!(fx.mgr.enqueue(&fx.chapters, 5).unwrap(), 2);
        wait_for(|| fx.chapters.iter().all(|c| state(&fx, *c) == DownloadState::Completed)).await;

        let pages = fx.mgr.offline_pages(ch1).unwrap();
        assert_eq!(pages.len(), 4);
        let local = fx.mgr.resolve_local(&pages[2].image_url).unwrap();
        assert_eq!(std::fs::read_to_string(local).unwrap(), "IMG/img/c/1/3");
        let item = fx
            .mgr
            .list()
            .unwrap()
            .into_iter()
            .find(|i| i.chapter_id == ch1)
            .unwrap();
        assert_eq!((item.pages_done, item.pages_total), (4, 4));
        assert_eq!(fx.mgr.storage().unwrap().chapters, 2);
        assert!(fx.mgr.storage().unwrap().total_bytes > 0);
        // paths outside the downloads directory are refused
        assert!(fx.mgr.resolve_local("file:///etc/passwd").is_err());
        // re-enqueueing a finished chapter does nothing
        assert_eq!(fx.mgr.enqueue(&[ch1], 6).unwrap(), 0);

        // "Restart": a new manager over the same database and directory still sees the files,
        // and nothing needs the network any more.
        let before = server.seen().len();
        let ext2 = Arc::new(
            ExtensionManager::new(
                fx.dir.path().join("ext2"),
                Arc::new(HttpClient::new(Duration::ZERO).unwrap()),
                Arc::new(Settings::default()),
            )
            .unwrap(),
        );
        let mgr2 = DownloadManager::new(
            fx.db.clone(),
            ext2,
            Arc::new(HttpClient::new(Duration::ZERO).unwrap()),
            fx.dir.path().join("downloads"),
            tokio::runtime::Handle::current(),
        )
        .unwrap();
        assert_eq!(mgr2.offline_pages(ch1).unwrap().len(), 4);
        assert_eq!(server.seen().len(), before);

        // deleting removes rows and files
        fx.mgr.delete_chapter(ch1).unwrap();
        assert!(fx.mgr.offline_pages(ch1).is_none());
        assert!(!fx
            .dir
            .path()
            .join("downloads")
            .join(fx.manga.to_string())
            .join(ch1.to_string())
            .exists());
        fx.mgr.delete_manga(fx.manga).unwrap();
        assert!(fx.mgr.list().unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pause_resume_retry_and_cancel() {
        let block = Arc::new(AtomicBool::new(true));
        let fail = Arc::new(AtomicBool::new(true));
        let (b, f) = (block.clone(), fail.clone());
        let server = serve(move |r| {
            if r.path == "/img/c/1/2" {
                while b.load(Ordering::SeqCst) {
                    tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(10)));
                }
            }
            if r.path == "/img/c/2/2" && f.load(Ordering::SeqCst) {
                return MockResponse::status(500, "boom");
            }
            MockResponse::status(200, &format!("IMG{}", r.path))
        })
        .await;
        let fx = fixture(&server).await;
        let (ch2, ch1) = (fx.chapters[0], fx.chapters[1]);

        fx.mgr.enqueue(&[ch1], 1).unwrap();
        wait_for(|| server.count("/img/c/1/2") >= 1).await;
        assert_eq!(state(&fx, ch1), DownloadState::Downloading);
        fx.mgr.pause(ch1).unwrap();
        assert_eq!(state(&fx, ch1), DownloadState::Paused);
        block.store(false, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(state(&fx, ch1), DownloadState::Paused, "a paused chapter stays paused");
        assert!(fx.mgr.offline_pages(ch1).is_none());

        // resume continues with the pages that are missing (page 1 is not fetched twice)
        let first_fetches = server.count("/img/c/1/1");
        fx.mgr.resume(ch1).unwrap();
        wait_for(|| state(&fx, ch1) == DownloadState::Completed).await;
        assert!(server.count("/img/c/1/1") <= first_fetches + 1);
        assert_eq!(fx.mgr.offline_pages(ch1).unwrap().len(), 4);

        // a failing page fails the chapter (partial files stay), retry finishes it
        fx.mgr.enqueue(&[ch2], 2).unwrap();
        wait_for(|| state(&fx, ch2) == DownloadState::Failed).await;
        let failed = fx
            .mgr
            .list()
            .unwrap()
            .into_iter()
            .find(|i| i.chapter_id == ch2)
            .unwrap();
        assert!(failed.error.unwrap().contains("500"));
        fail.store(false, Ordering::SeqCst);
        assert_eq!(fx.mgr.retry_failed().unwrap(), 1);
        wait_for(|| state(&fx, ch2) == DownloadState::Completed).await;

        // cancel removes the queue entry and the partial files
        fx.mgr.delete_chapter(ch2).unwrap();
        fx.db.set_progress(ch1, 3, true, 9).unwrap();
        assert_eq!(fx.mgr.delete_read().unwrap(), 1);
        assert!(fx.mgr.list().unwrap().is_empty());
        fx.mgr.gc();
        assert!(std::fs::read_dir(fx.dir.path().join("downloads"))
            .unwrap()
            .next()
            .is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn interrupted_downloads_are_queued_again_and_orphans_collected() {
        let server = serve(|_| MockResponse::status(200, "x")).await;
        let fx = fixture(&server).await;
        let ch = fx.chapters[0];
        fx.db.enqueue_download(ch, 1).unwrap();
        assert!(fx.db.begin_download(ch).unwrap());
        assert_eq!(state(&fx, ch), DownloadState::Downloading);
        fx.db.requeue_interrupted_downloads().unwrap();
        assert_eq!(state(&fx, ch), DownloadState::Queued);
        // a directory without a row is garbage
        let orphan = fx.dir.path().join("downloads/999/888");
        std::fs::create_dir_all(&orphan).unwrap();
        fx.mgr.gc();
        assert!(!orphan.exists());
        // files that disappeared turn a completed chapter into a failed one (reader goes online)
        fx.db.insert_completed_download(ch, fx.manga, 2, 10, 1).unwrap();
        assert!(fx.mgr.offline_pages(ch).is_none());
        assert_eq!(state(&fx, ch), DownloadState::Failed);
    }

    fn other_edition(db: &Database, source: &str) -> (i64, i64) {
        let manga = db
            .upsert_manga(&MangaInfo {
                source_id: source.into(),
                url: "/m".into(),
                title: "Offline".into(),
                ..Default::default()
            })
            .unwrap();
        db.sync_chapters(
            manga,
            &[ChapterInfo {
                url: "/c/9".into(),
                name: "Ch 9".into(),
                number: 9.0,
                scanlator: None,
                date_upload: 0,
                alt: false,
            }],
            1,
        )
        .unwrap();
        (manga, db.chapters(manga).unwrap()[0].id)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn library_groups_per_title_and_source_and_keeps_covers_offline() {
        let server = serve(|r| MockResponse::status(200, &format!("IMG{}", r.path))).await;
        let fx = fixture(&server).await;
        // the cover is stored with the downloads, not in the (clearable) image cache
        fx.db
            .upsert_manga(&MangaInfo {
                source_id: "off".into(),
                url: "/m".into(),
                title: "Offline".into(),
                cover_url: Some(format!("{}/cover.png", server.base)),
                ..Default::default()
            })
            .unwrap();
        // a second edition with the very same title from another source must stay separate
        let (other, other_ch) = other_edition(&fx.db, "gone");
        assert!(fx.mgr.library().unwrap().is_empty());

        fx.mgr.enqueue(&fx.chapters, 5).unwrap();
        fx.mgr.enqueue(&[other_ch], 5).unwrap();
        wait_for(|| fx.chapters.iter().all(|c| state(&fx, *c) == DownloadState::Completed)).await;
        wait_for(|| state(&fx, other_ch) == DownloadState::Failed).await;

        let library = fx.mgr.library().unwrap();
        assert_eq!(library.len(), 2, "{library:?}");
        let main = library.iter().find(|m| m.manga_id == fx.manga).unwrap();
        assert_eq!(
            (main.chapters_downloaded, main.chapters_active, main.chapters_failed),
            (2, 0, 0)
        );
        assert_eq!(
            (main.title.as_str(), main.source_id.as_str(), main.source_name.as_str()),
            ("Offline", "off", "Off")
        );
        assert!(main.bytes > 0 && main.last_downloaded_at > 0);
        let ghost = library.iter().find(|m| m.manga_id == other).unwrap();
        // the extension is not installed: the card still shows, named by its id, with the failure
        assert_eq!(
            (
                ghost.chapters_downloaded,
                ghost.chapters_failed,
                ghost.source_name.as_str()
            ),
            (0, 1, "gone")
        );

        let cover = main.cover_url.clone().unwrap();
        assert!(cover.starts_with(FILE_SCHEME), "{cover}");
        assert_eq!(
            std::fs::read_to_string(fx.mgr.resolve_local(&cover).unwrap()).unwrap(),
            "IMG/cover.png"
        );

        // chapter list of the title: newest first, like the title page
        let names: Vec<String> = fx
            .mgr
            .manga_downloads(fx.manga)
            .unwrap()
            .into_iter()
            .map(|i| i.chapter_name)
            .collect();
        assert_eq!(names, ["Ch 2", "Ch 1"]);
        let readable = fx.db.downloaded_chapters(fx.manga).unwrap();
        assert_eq!(readable.iter().map(|c| c.number).collect::<Vec<_>>(), [2.0, 1.0]);
        assert!(fx.db.downloaded_chapters(other).unwrap().is_empty());

        // deleting one chapter keeps the card and its cover; the last one removes both
        fx.mgr.delete_chapter(fx.chapters[0]).unwrap();
        let library = fx.mgr.library().unwrap();
        assert_eq!(
            library
                .iter()
                .find(|m| m.manga_id == fx.manga)
                .unwrap()
                .chapters_downloaded,
            1
        );
        assert!(fx.mgr.cover_path(fx.manga).is_file());
        fx.mgr.delete_manga(fx.manga).unwrap();
        assert!(!fx.mgr.cover_path(fx.manga).exists());
        assert_eq!(fx.mgr.library().unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn downloaded_chapters_survive_the_source_dropping_them() {
        let server = serve(|r| MockResponse::status(200, &format!("IMG{}", r.path))).await;
        let fx = fixture(&server).await;
        let ch1 = *fx.chapters.last().unwrap();
        fx.mgr.enqueue(&[ch1], 5).unwrap();
        wait_for(|| state(&fx, ch1) == DownloadState::Completed).await;

        // the source now lists only chapter 2: chapter 1 is kept because it is on the device
        let only_two = ChapterInfo {
            url: "/c/2".into(),
            name: "Ch 2".into(),
            number: 2.0,
            scanlator: None,
            date_upload: 0,
            alt: false,
        };
        fx.db.sync_chapters(fx.manga, &[only_two], 9).unwrap();
        assert_eq!(fx.mgr.offline_pages(ch1).unwrap().len(), 4);
        assert_eq!(fx.db.downloaded_chapters(fx.manga).unwrap().len(), 1);
        // the title page still lists it next to the chapter the source does have
        assert_eq!(fx.db.chapters(fx.manga).unwrap().len(), 2);
        fx.mgr.gc();
        assert!(fx.mgr.offline_pages(ch1).is_some());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn failures_are_explained_and_offline_ones_retry() {
        assert_eq!(
            explain(&VelvetError::Io("No space left on device (os error 28)".into())),
            STORAGE_FULL_ERROR
        );
        assert_eq!(
            explain(&VelvetError::Network("error sending request".into())),
            OFFLINE_ERROR
        );
        assert!(explain(&VelvetError::Network("HTTP 404 for http://x/1".into())).contains("no longer available"));
        assert!(explain(&VelvetError::Network("HTTP 503 for http://x/1".into())).contains("answered with an error"));

        // a page the source no longer has fails the chapter with a readable reason...
        let server = serve(|r| {
            if r.path == "/img/c/1/3" {
                MockResponse::status(404, "gone")
            } else {
                MockResponse::status(200, &format!("IMG{}", r.path))
            }
        })
        .await;
        let fx = fixture(&server).await;
        let (ch2, ch1) = (fx.chapters[0], fx.chapters[1]);
        fx.mgr.enqueue(&[ch1], 5).unwrap();
        wait_for(|| state(&fx, ch1) == DownloadState::Failed).await;
        let item = fx
            .mgr
            .list()
            .unwrap()
            .into_iter()
            .find(|i| i.chapter_id == ch1)
            .unwrap();
        assert!(item.error.unwrap().contains("no longer available"));
        // ...and the pages that did arrive are kept for the retry instead of being fetched again
        assert!(fx.mgr.offline_pages(ch1).is_none());
        assert!(fx.mgr.staging_dir_for(fx.manga, ch1).join("0000.img").is_file());

        // only "offline" failures are restarted automatically when the connection returns
        fx.db.enqueue_download(ch2, 6).unwrap();
        fx.db
            .set_download_state(ch2, DownloadState::Failed, Some(OFFLINE_ERROR))
            .unwrap();
        assert_eq!(fx.mgr.retry_offline_failures().unwrap(), 1);
        wait_for(|| state(&fx, ch2) == DownloadState::Completed).await;
        assert_eq!(state(&fx, ch1), DownloadState::Failed);
    }
}

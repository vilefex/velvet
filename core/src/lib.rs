//! Velvet core.
//!
//! Everything that is not UI lives here: networking, HTML parsing, the image
//! cache, SQLite storage and the extension engine (declarative / QuickJS /
//! Wasm). The public surface is exported to Swift with UniFFI proc-macros.

pub mod backup;
pub mod cache;
pub mod db;
pub mod domain;
pub mod downloads;
pub mod error;
pub mod filters;
pub mod html;
pub mod models;
pub mod net;
pub mod secrets;
pub mod settings;
pub mod source;
pub mod tracking;

#[cfg(test)]
pub mod testutil;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

pub use error::{Result, VelvetError};
pub use models::*;

use backup::{BackupFile, BackupInfo, RestoreMode, RestoreSummary};
use cache::ImageCache;
use db::Database;
use downloads::{DownloadItem, DownloadManager, DownloadStorage, DownloadedManga};
use filters::{Filter, FilterSelection};
use net::HttpClient;
use secrets::{SecretStore, Vault};
use settings::{Settings, ADULT_KEY};
use source::extensions::ExtensionManager;
use tracking::{
    AuthRequest, AutoLinkSummary, BulkSyncReport, SyncReport, TrackEntry, TrackSearchResult, TrackUpdate,
    TrackerAccount, TrackerApp, TrackerInfo, TrackingManager,
};

uniffi::setup_scaffolding!();

const IMAGE_CACHE_BYTES: u64 = 512 * 1024 * 1024;
const UPDATE_CONCURRENCY: usize = 4;
const PREFETCH_CONCURRENCY: usize = 3;

/// What an extension's account script returns.
#[derive(serde::Deserialize)]
struct AccountData {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    lists: Vec<AccountList>,
}

#[derive(serde::Deserialize)]
struct AccountList {
    name: String,
    items: Vec<ImportItem>,
}

/// Puts titles of one account list into the library. Titles already stored keep their details.
fn import_list(
    db: &Database,
    source_id: &str,
    list: &str,
    items: &[ImportItem],
    summary: &mut ImportSummary,
    seen: &mut std::collections::HashSet<String>,
) -> Result<()> {
    let list = list.trim();
    let mut used = false;
    for item in items.iter().filter(|i| !i.url.trim().is_empty()) {
        let (id, favorite) = match db.find_manga(source_id, &item.url)? {
            Some(found) => found,
            None => {
                let title = item.title.trim();
                let id = db.upsert_manga(&MangaInfo {
                    source_id: source_id.to_string(),
                    url: item.url.clone(),
                    title: if title.is_empty() {
                        item.url.clone()
                    } else {
                        title.to_string()
                    },
                    cover_url: item.cover_url.clone(),
                    ..Default::default()
                })?;
                (id, false)
            }
        };
        if !favorite {
            db.set_favorite(id, true, now_ms())?;
        }
        if seen.insert(item.url.clone()) {
            if favorite {
                summary.existing += 1;
            } else {
                summary.added += 1;
            }
        }
        if !list.is_empty() {
            db.add_to_category(id, list)?;
            used = true;
        }
    }
    if used {
        summary.lists += 1;
    }
    Ok(())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Entry point used by the Swift app. Create one instance and keep it alive.
#[derive(uniffi::Object)]
pub struct VelvetCore {
    db: Arc<Database>,
    http: Arc<HttpClient>,
    extensions: Arc<ExtensionManager>,
    settings: Arc<Settings>,
    images: Arc<ImageCache>,
    prefetch: Arc<Semaphore>,
    data_dir: PathBuf,
    /// Background work that must not depend on the caller's async context (downloads, tracker sync).
    runtime: Option<tokio::runtime::Runtime>,
    downloads: Arc<DownloadManager>,
    tracking: Arc<TrackingManager>,
    vault: Arc<Vault>,
    filter_cache: Mutex<HashMap<String, Vec<Filter>>>,
    update_running: Arc<AtomicBool>,
    update_cancel: watch::Sender<bool>,
}

/// Clears the "library update running" flag however the update ends.
struct RunningGuard(Arc<AtomicBool>);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Drop for VelvetCore {
    fn drop(&mut self) {
        // Dropping a runtime inside an async context would panic.
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

async fn cancelled(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

#[uniffi::export]
impl VelvetCore {
    /// `data_dir` holds the database and extensions (back it up),
    /// `cache_dir` holds re-downloadable images.
    #[uniffi::constructor]
    pub fn new(data_dir: String, cache_dir: String) -> Result<Arc<Self>> {
        let data_dir = PathBuf::from(data_dir);
        let cache_dir = PathBuf::from(cache_dir);
        std::fs::create_dir_all(&data_dir)?;
        let http = Arc::new(HttpClient::new(Duration::from_millis(250))?);
        let db = Arc::new(Database::open(&data_dir.join("velvet.sqlite"))?);
        let settings = Arc::new(Settings::from_pairs(db.settings()?));
        let extensions = Arc::new(ExtensionManager::new(
            data_dir.join("extensions"),
            http.clone(),
            settings.clone(),
        )?);
        let images = Arc::new(ImageCache::new(
            cache_dir.join("images"),
            IMAGE_CACHE_BYTES,
            http.clone(),
        )?);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("velvet-bg")
            .enable_all()
            .build()
            .map_err(|e| VelvetError::Io(e.to_string()))?;
        let downloads = DownloadManager::new(
            db.clone(),
            extensions.clone(),
            http.clone(),
            data_dir.join("downloads"),
            runtime.handle().clone(),
        )?;
        let vault = Arc::new(Vault::default());
        let tracking = Arc::new(TrackingManager::new(
            db.clone(),
            vault.clone(),
            settings.clone(),
            http.clone(),
        ));
        Ok(Arc::new(Self {
            db,
            http,
            extensions,
            settings,
            images,
            prefetch: Arc::new(Semaphore::new(PREFETCH_CONCURRENCY)),
            data_dir,
            runtime: Some(runtime),
            downloads,
            tracking,
            vault,
            filter_cache: Mutex::new(HashMap::new()),
            update_running: Arc::new(AtomicBool::new(false)),
            update_cancel: watch::channel(false).0,
        }))
    }

    /// Hands the secure credential store (iOS Keychain) to the core. Call it right after creating
    /// the core; tracker sign-in is refused until a store is attached.
    pub fn set_secret_store(&self, store: Arc<dyn SecretStore>) {
        self.vault.attach(store);
    }

    // -------------------------------------------------------------- settings

    /// A stored user setting (`None` when unset).
    pub fn setting(&self, key: String) -> Option<String> {
        self.settings.get(&key)
    }

    /// Stores (or, with `None`, removes) a user setting. Extensions see it as `velvet.settings[key]`.
    pub fn set_setting(&self, key: String, value: Option<String>) -> Result<()> {
        self.db.set_setting(&key, value.as_deref())?;
        self.settings.set(&key, value.as_deref());
        Ok(())
    }

    /// Whether 18+ content is enabled (`velvet.adult` in extensions).
    pub fn adult_enabled(&self) -> bool {
        self.settings.get(ADULT_KEY).as_deref() == Some("1")
    }

    pub fn set_adult_enabled(&self, enabled: bool) -> Result<()> {
        let value = if enabled { Some("1".to_string()) } else { None };
        self.set_setting(ADULT_KEY.to_string(), value)
    }

    // ------------------------------------------------------------ extensions

    pub fn sources(&self) -> Vec<SourceInfo> {
        self.extensions.list()
    }

    pub fn install_extension(&self, manifest_json: String, payload: Vec<u8>) -> Result<SourceInfo> {
        self.extensions.install(&manifest_json, &payload)
    }

    pub fn remove_extension(&self, id: String) -> Result<()> {
        self.extensions.remove(&id)
    }

    // ------------------------------------------------- source domain & account

    /// Switches a source to another domain; `None` or the manifest's own domain restores the default.
    pub fn set_source_domain(&self, source_id: String, domain: Option<String>) -> Result<()> {
        let info = self.extensions.get(&source_id)?.info();
        let value = match domain.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
            Some(input) => {
                let host = domain::normalize(input)
                    .ok_or_else(|| VelvetError::Extension(format!("`{input}` is not a domain")))?;
                (domain::host_of(&info.default_base_url).as_ref() != Some(&host)).then_some(host)
            }
            None => None,
        };
        self.filter_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&source_id);
        self.set_setting(domain::setting_key(&source_id), value)
    }

    /// Imports what the extension's account script returned (JSON).
    pub fn import_account(&self, source_id: String, json: String) -> Result<ImportSummary> {
        self.extensions.get(&source_id)?;
        let data: AccountData = serde_json::from_str(&json)?;
        if let Some(message) = data.error {
            return Err(VelvetError::Extension(message));
        }
        let mut summary = ImportSummary {
            username: data.username,
            ..Default::default()
        };
        let mut seen = Default::default();
        for list in &data.lists {
            import_list(&self.db, &source_id, &list.name, &list.items, &mut summary, &mut seen)?;
        }
        Ok(summary)
    }

    /// Adds titles picked from a page to the library, optionally into the category `list`.
    pub fn import_items(&self, source_id: String, list: String, items: Vec<ImportItem>) -> Result<ImportSummary> {
        self.extensions.get(&source_id)?;
        let mut summary = ImportSummary::default();
        let mut seen = Default::default();
        import_list(&self.db, &source_id, &list, &items, &mut summary, &mut seen)?;
        Ok(summary)
    }

    // --------------------------------------------------------------- library

    /// Stores (or refreshes) a manga from a source listing and returns its id.
    pub fn save_manga(&self, manga: MangaInfo) -> Result<i64> {
        self.db.upsert_manga(&manga)
    }

    pub fn manga(&self, id: i64) -> Result<StoredManga> {
        self.db.get_manga(id)
    }

    pub fn set_favorite(&self, manga_id: i64, favorite: bool) -> Result<()> {
        self.db.set_favorite(manga_id, favorite, now_ms())
    }

    pub fn library(&self, category_id: Option<i64>) -> Result<Vec<LibraryManga>> {
        self.db.library(category_id)
    }

    pub fn chapters(&self, manga_id: i64) -> Result<Vec<StoredChapter>> {
        self.db.chapters(manga_id)
    }

    /// Hands a cookie obtained in the in-app browser to the HTTP client.
    pub fn add_cookie(&self, url: String, cookie: String) -> Result<()> {
        self.http.add_cookie(&url, &cookie)
    }

    /// The `User-Agent` the HTTP client sends (the in-app browser must use the same one,
    /// anti-bot clearance cookies are bound to it).
    pub fn user_agent(&self) -> String {
        net::USER_AGENT.to_string()
    }

    /// Translators that have chapters for this title (most chapters first).
    pub fn translators(&self, manga_id: i64) -> Result<Vec<TranslatorInfo>> {
        self.db.translators(manga_id)
    }

    /// Chooses whose chapters are listed for a title; `None` restores the source default.
    pub fn set_translator(&self, manga_id: i64, translator: Option<String>) -> Result<()> {
        self.db.set_translator(manga_id, translator.as_deref())
    }

    pub fn chapter(&self, chapter_id: i64) -> Result<StoredChapter> {
        self.db.get_chapter(chapter_id)
    }

    pub fn set_chapter_progress(&self, chapter_id: i64, last_page: u32, read: bool) -> Result<()> {
        self.db.set_progress(chapter_id, last_page, read, now_ms())?;
        if read {
            let chapter = self.db.get_chapter(chapter_id)?;
            self.db.raise_progress_override(chapter.manga_id, chapter.number)?;
            self.track_read(vec![chapter.manga_id]);
        }
        Ok(())
    }

    /// Marking a chapter read also marks all chapters before it; marking it unread also clears
    /// all chapters after it. Linked trackers follow.
    pub fn mark_chapters_read(&self, chapter_ids: Vec<i64>, read: bool) -> Result<()> {
        self.track_read(self.db.mark_read_cascade(&chapter_ids, read)?);
        Ok(())
    }

    pub fn set_chapter_bookmark(&self, chapter_id: i64, bookmark: bool) -> Result<()> {
        self.db.set_bookmark(chapter_id, bookmark)
    }

    pub fn history(&self, limit: u32) -> Result<Vec<HistoryItem>> {
        self.db.history(limit)
    }

    pub fn clear_history(&self) -> Result<()> {
        self.db.clear_history()
    }

    pub fn recent_updates(&self, limit: u32) -> Result<Vec<UpdateItem>> {
        self.db.recent_updates(limit)
    }

    pub fn categories(&self) -> Result<Vec<LibraryCategory>> {
        self.db.categories()
    }

    pub fn create_category(&self, name: String) -> Result<i64> {
        self.db.create_category(&name)
    }

    pub fn rename_category(&self, id: i64, name: String) -> Result<()> {
        self.db.rename_category(id, &name)
    }

    pub fn delete_category(&self, id: i64) -> Result<()> {
        self.db.delete_category(id)
    }

    pub fn set_manga_categories(&self, manga_id: i64, category_ids: Vec<i64>) -> Result<()> {
        self.db.set_manga_categories(manga_id, &category_ids)
    }

    pub fn manga_categories(&self, manga_id: i64) -> Result<Vec<i64>> {
        self.db.manga_categories(manga_id)
    }

    // ----------------------------------------------------------------- cache

    pub fn image_cache_size(&self) -> u64 {
        self.images.size_bytes()
    }

    pub fn clear_image_cache(&self) -> Result<()> {
        self.images.clear()
    }

    // --------------------------------------------------------------- browse filters

    /// The filter selection saved for a source (empty = none).
    pub fn saved_filters(&self, source_id: String) -> Result<Vec<FilterSelection>> {
        self.db.saved_filters(&source_id)
    }

    /// Remembers the selection of a source. Each source has its own.
    pub fn save_filters(&self, source_id: String, selections: Vec<FilterSelection>) -> Result<()> {
        self.db.save_filters(&source_id, &selections, now_ms())
    }

    pub fn reset_filters(&self, source_id: String) -> Result<()> {
        self.db.save_filters(&source_id, &[], now_ms())
    }

    // ------------------------------------------------------------------- tracking

    pub fn tracker_services(&self) -> Result<Vec<TrackerInfo>> {
        self.tracking.services()
    }

    /// Hands the core the OAuth applications Velvet is published with: public client IDs and the
    /// token broker URL (empty when the build has none). Call it at launch; the user never enters these.
    pub fn configure_tracker_apps(&self, apps: Vec<TrackerApp>, token_broker: String) {
        self.tracking.configure_apps(apps, &token_broker);
    }

    /// Stores the public client ID of the OAuth application that was created for the signed-in user on the
    /// service's own website (AniList, MyAnimeList; see `TrackerInfo.needs_provisioning`).
    pub fn tracker_provision_client(&self, service: String, client_id: String) -> Result<()> {
        self.tracking.provision_client(&service, &client_id)
    }

    pub fn tracker_begin_auth(&self, service: String) -> Result<AuthRequest> {
        self.tracking.begin_auth(&service)
    }

    pub fn tracker_accounts(&self, service: Option<String>) -> Result<Vec<TrackerAccount>> {
        self.tracking.accounts(service.as_deref())
    }

    pub fn tracker_remove_account(&self, account_id: i64) -> Result<()> {
        self.tracking.remove_account(account_id)
    }

    pub fn tracker_set_auto_sync(&self, account_id: i64, enabled: bool) -> Result<()> {
        self.tracking.set_auto_sync(account_id, enabled)
    }

    pub fn track_entries(&self, manga_id: i64) -> Result<Vec<TrackEntry>> {
        self.tracking.entries(manga_id)
    }

    pub fn track_unbind(&self, entry_id: i64) -> Result<()> {
        self.tracking.unbind(entry_id)
    }

    // ------------------------------------------------------------------ downloads

    /// Queues chapters for offline reading; returns how many were added.
    pub fn download_chapters(&self, chapter_ids: Vec<i64>) -> Result<u32> {
        self.downloads.enqueue(&chapter_ids, now_ms())
    }

    pub fn downloads(&self) -> Result<Vec<DownloadItem>> {
        self.downloads.list()
    }

    /// The Downloads library: one entry per title with offline chapters or downloads in progress.
    pub fn downloads_library(&self) -> Result<Vec<DownloadedManga>> {
        self.downloads.library()
    }

    /// Every download of one title (any state) in chapter-list order.
    pub fn manga_downloads(&self, manga_id: i64) -> Result<Vec<DownloadItem>> {
        self.downloads.manga_downloads(manga_id)
    }

    /// The completely downloaded chapters of a title, ready for the reader (chapter-list order,
    /// independent of the chosen translator).
    pub fn downloaded_chapters(&self, manga_id: i64) -> Result<Vec<StoredChapter>> {
        self.db.downloaded_chapters(manga_id)
    }

    /// Call when the network returns: downloads that failed only for lack of a connection restart.
    pub fn downloads_network_restored(&self) -> u32 {
        self.downloads.retry_offline_failures().unwrap_or(0)
    }

    /// Continues the queue (call at launch and when the network returns).
    pub fn downloads_resume(&self) {
        self.downloads.resume_queue();
    }

    pub fn download_pause(&self, chapter_id: i64) -> Result<()> {
        self.downloads.pause(chapter_id)
    }

    pub fn downloads_pause_all(&self) -> Result<()> {
        self.downloads.pause_all()
    }

    pub fn download_resume(&self, chapter_id: i64) -> Result<()> {
        self.downloads.resume(chapter_id)
    }

    pub fn downloads_resume_all(&self) -> Result<()> {
        self.downloads.resume_all()
    }

    pub fn downloads_retry_failed(&self) -> Result<u32> {
        self.downloads.retry_failed()
    }

    pub fn download_cancel(&self, chapter_id: i64) -> Result<()> {
        self.downloads.cancel(chapter_id)
    }

    pub fn download_delete(&self, chapter_id: i64) -> Result<()> {
        self.downloads.delete_chapter(chapter_id)
    }

    pub fn downloads_delete_manga(&self, manga_id: i64) -> Result<()> {
        self.downloads.delete_manga(manga_id)
    }

    pub fn downloads_delete_all(&self) -> Result<()> {
        self.downloads.delete_all()
    }

    /// Removes the offline copy of every chapter that was read; returns how many.
    pub fn downloads_delete_read(&self) -> Result<u32> {
        self.downloads.delete_read()
    }

    pub fn download_storage(&self) -> Result<DownloadStorage> {
        self.downloads.storage()
    }

    pub fn is_chapter_downloaded(&self, chapter_id: i64) -> bool {
        self.downloads.is_downloaded(chapter_id)
    }

    /// Directory of the offline files (the app excludes it from iCloud backups).
    pub fn downloads_dir(&self) -> String {
        self.downloads.dir().to_string_lossy().into_owned()
    }

    // -------------------------------------------------------------------- backups

    /// Saved backups in the app's backup folder, newest first.
    pub fn backups(&self) -> Vec<BackupFile> {
        backup::list(&self.data_dir.join("backups"))
    }

    pub fn delete_backup(&self, path: String) -> Result<()> {
        let path = PathBuf::from(path);
        if path.parent() != Some(self.data_dir.join("backups").as_path()) {
            return Err(VelvetError::Backup("not a backup of this app".into()));
        }
        std::fs::remove_file(path)?;
        Ok(())
    }

    // ----------------------------------------------------------- library updates

    /// Stops a running [`update_library`](VelvetCore::update_library) (background task expired,
    /// user cancelled). The titles refreshed so far keep their new chapters.
    pub fn cancel_library_update(&self) {
        self.update_cancel.send_replace(true);
    }

    pub fn is_library_update_running(&self) -> bool {
        self.update_running.load(Ordering::SeqCst)
    }

    /// Epoch millis of the last finished library update (`0` = never).
    pub fn last_library_update(&self) -> i64 {
        self.settings
            .get(LAST_UPDATE_KEY)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }
}

const LAST_UPDATE_KEY: &str = "library.last_update";

impl VelvetCore {
    fn spawn_bg<F>(&self, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        if let Some(rt) = &self.runtime {
            rt.spawn(fut);
        }
    }

    /// Tells the trackers that chapters of these titles were read (runs in the background).
    fn track_read(&self, manga_ids: Vec<i64>) {
        for manga_id in manga_ids {
            let tracking = self.tracking.clone();
            self.spawn_bg(async move { tracking.on_chapters_read(manga_id).await });
        }
    }
}

/// Network-bound API: exported as `async throws` functions in Swift.
#[uniffi::export(async_runtime = "tokio")]
impl VelvetCore {
    pub async fn popular(&self, source_id: String, page: u32) -> Result<MangasPage> {
        self.extensions.get(&source_id)?.popular(page).await
    }

    pub async fn latest(&self, source_id: String, page: u32) -> Result<MangasPage> {
        self.extensions.get(&source_id)?.latest(page).await
    }

    pub async fn search(&self, source_id: String, query: String, page: u32) -> Result<MangasPage> {
        self.extensions.get(&source_id)?.search(&query, page).await
    }

    /// Script that reads the account's lists inside the signed-in page, if the source has one.
    pub async fn account_script(&self, source_id: String) -> Result<Option<String>> {
        self.extensions.get(&source_id)?.account_script().await
    }

    /// Which of the page's links are titles of this source.
    pub async fn resolve_links(&self, source_id: String, links: Vec<PageLink>) -> Result<Vec<ImportItem>> {
        self.extensions.get(&source_id)?.resolve_links(&links).await
    }

    /// Refreshes details and chapter list of a stored manga. Returns the
    /// number of newly discovered chapters.
    pub async fn refresh_manga(&self, manga_id: i64) -> Result<u32> {
        refresh_manga(self.db.clone(), self.extensions.clone(), manga_id).await
    }

    /// Refreshes every favourite (4 at a time). Only one update runs at a time: a second call
    /// fails with `Busy`. [`cancel_library_update`](VelvetCore::cancel_library_update) stops it early.
    pub async fn update_library(&self) -> Result<UpdateSummary> {
        if self.update_running.swap(true, Ordering::SeqCst) {
            return Err(VelvetError::Busy("a library update is already running".into()));
        }
        let _guard = RunningGuard(self.update_running.clone());
        self.update_cancel.send_replace(false);
        let mut cancel = self.update_cancel.subscribe();

        let ids = self.db.favorite_ids()?;
        let gate = Arc::new(Semaphore::new(UPDATE_CONCURRENCY));
        let mut tasks = JoinSet::new();
        for id in ids {
            let (db, ext, gate) = (self.db.clone(), self.extensions.clone(), gate.clone());
            tasks.spawn(async move {
                let _permit = gate.acquire_owned().await;
                refresh_manga(db, ext, id).await
            });
        }
        let mut summary = UpdateSummary::default();
        let mut network_failures = 0;
        loop {
            tokio::select! {
                _ = cancelled(&mut cancel) => {
                    tasks.abort_all();
                    while tasks.join_next().await.is_some() {}
                    summary.cancelled = true;
                    break;
                }
                res = tasks.join_next() => match res {
                    None => break,
                    Some(Ok(Ok(new))) => {
                        summary.updated_manga += 1;
                        summary.new_chapters += new;
                    }
                    Some(Ok(Err(e))) => {
                        summary.failed += 1;
                        // JS / Wasm extensions report a failed request as an extension error
                        if matches!(&e, VelvetError::Network(_)) || matches!(&e, VelvetError::Extension(m) if m.contains("network error")) {
                            network_failures += 1;
                        }
                    }
                    Some(Err(_)) => summary.failed += 1,
                }
            }
        }
        summary.offline = !summary.cancelled
            && summary.updated_manga == 0
            && network_failures > 0
            && network_failures == summary.failed;
        if !summary.cancelled && !summary.offline {
            let _ = self.db.set_setting(LAST_UPDATE_KEY, Some(&now_ms().to_string()));
            self.settings.set(LAST_UPDATE_KEY, Some(&now_ms().to_string()));
        }
        // chapters that vanished upstream take their offline files with them
        self.downloads.gc();
        // updates that could not be sent earlier (offline) go out now
        if !summary.offline {
            self.tracking.sync_pending().await;
        }
        Ok(summary)
    }

    // ---------------------------------------------------------------- filters

    /// Filters offered by a source (empty for sources without filters). Cached per source version.
    pub async fn browse_filters(&self, source_id: String) -> Result<Vec<Filter>> {
        let source = self.extensions.get(&source_id)?;
        let key = format!("{source_id}@{}", source.info().version);
        if let Some(f) = self.filter_cache.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
            return Ok(f.clone());
        }
        let filters = source.filters().await?;
        self.filter_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key, filters.clone());
        Ok(filters)
    }

    /// Search with filters. The selection is checked against the source's current filters first;
    /// passing `None` uses the selection saved for the source.
    pub async fn search_filtered(
        &self,
        source_id: String,
        query: String,
        page: u32,
        selections: Option<Vec<FilterSelection>>,
    ) -> Result<MangasPage> {
        let selections = match selections {
            Some(s) => s,
            None => self.db.saved_filters(&source_id)?,
        };
        let filters = self.browse_filters(source_id.clone()).await?;
        let clean = filters::sanitize(&filters, &selections);
        self.extensions
            .get(&source_id)?
            .search_filtered(&query, page, &clean)
            .await
    }

    // ------------------------------------------------------------------ tracking

    /// Finishes a browser sign-in with the URL the in-app browser was redirected to.
    pub async fn tracker_complete_auth(&self, service: String, callback_url: String) -> Result<TrackerAccount> {
        self.tracking.complete_auth(&service, &callback_url).await
    }

    /// Finishes a web sign-in of a service without OAuth (Kitsu, MangaUpdates): `token` is the API session
    /// the service's own website created in the in-app web view. It is verified before it is stored.
    pub async fn tracker_complete_web_session(
        &self,
        service: String,
        token: String,
        refresh_token: Option<String>,
        expires_in: Option<i64>,
    ) -> Result<TrackerAccount> {
        self.tracking
            .complete_web_session(&service, &token, refresh_token, expires_in)
            .await
    }

    pub async fn tracker_login_password(
        &self,
        service: String,
        username: String,
        password: String,
    ) -> Result<TrackerAccount> {
        self.tracking.login_password(&service, &username, &password).await
    }

    pub async fn track_search(&self, account_id: i64, query: String) -> Result<Vec<TrackSearchResult>> {
        self.tracking.search(account_id, &query).await
    }

    /// Links a title to a tracker entry and imports / merges the progress.
    pub async fn track_bind(&self, manga_id: i64, account_id: i64, found: TrackSearchResult) -> Result<SyncReport> {
        self.tracking.bind(manga_id, account_id, found).await
    }

    pub async fn track_update(&self, entry_id: i64, update: TrackUpdate) -> Result<SyncReport> {
        self.tracking.update_entry(entry_id, update).await
    }

    /// Manual two-way synchronisation of one entry.
    pub async fn track_update_all(&self, manga_id: i64, update: TrackUpdate) -> Result<BulkSyncReport> {
        self.tracking.update_all(manga_id, update).await
    }

    pub async fn track_sync(&self, entry_id: i64) -> Result<SyncReport> {
        self.tracking.sync_entry(entry_id, true).await
    }

    /// Delivers updates that could not be sent earlier; returns how many succeeded.
    pub async fn track_sync_pending(&self) -> u32 {
        self.tracking.sync_pending().await
    }

    /// Renews tokens that are about to expire and flags dead sessions (call at launch).
    pub async fn track_refresh_sessions(&self) -> u32 {
        self.tracking.refresh_sessions().await
    }

    pub async fn track_auto_link(&self, account_id: i64) -> Result<AutoLinkSummary> {
        self.tracking.auto_link_library(account_id).await
    }

    // -------------------------------------------------------------------- backups

    /// Writes a backup into the app's backup folder and returns its path.
    pub async fn create_backup(&self, include_downloads: bool) -> Result<String> {
        let (db, dl, dir) = (self.db.clone(), self.downloads.clone(), self.data_dir.join("backups"));
        let installed: Vec<(String, u32)> = self.extensions.list().into_iter().map(|s| (s.id, s.version)).collect();
        let now = now_ms();
        tokio::task::spawn_blocking(move || {
            let path = dir.join(format!("velvet-{now}.{}", backup::EXTENSION));
            backup::create(&db, include_downloads.then_some(&*dl), &installed, &path, now)?;
            Ok(path.to_string_lossy().into_owned())
        })
        .await
        .map_err(|e| VelvetError::Io(e.to_string()))?
    }

    /// Verifies a backup file (format, version, checksums) and describes it.
    pub async fn inspect_backup(&self, path: String) -> Result<BackupInfo> {
        tokio::task::spawn_blocking(move || backup::inspect(std::path::Path::new(&path)))
            .await
            .map_err(|e| VelvetError::Io(e.to_string()))?
    }

    pub async fn restore_backup(&self, path: String, mode: RestoreMode) -> Result<RestoreSummary> {
        let (db, dl, data_dir) = (self.db.clone(), self.downloads.clone(), self.data_dir.clone());
        let installed: Vec<(String, u32)> = self.extensions.list().into_iter().map(|s| (s.id, s.version)).collect();
        let now = now_ms();
        let (summary, settings) = tokio::task::spawn_blocking(move || {
            backup::restore(&db, &dl, &data_dir, std::path::Path::new(&path), mode, &installed, now)
        })
        .await
        .map_err(|e| VelvetError::Io(e.to_string()))??;
        for (k, v) in settings {
            self.settings.set(&k, Some(&v));
        }
        Ok(summary)
    }

    /// Resolves the page list of a stored chapter.
    pub async fn chapter_pages(&self, chapter_id: i64) -> Result<PageList> {
        // A chapter that is completely on disk opens without any network access.
        if let Some(pages) = self.downloads.offline_pages(chapter_id) {
            return Ok(PageList { pages, referer: None });
        }
        let chapter = self.db.get_chapter(chapter_id)?;
        let manga = self.db.get_manga(chapter.manga_id)?;
        let source = self.extensions.get(&manga.info.source_id)?;
        let pages = source.pages(&chapter.url).await?;
        Ok(PageList {
            pages,
            referer: Some(source.info().base_url),
        })
    }

    /// Downloads (or reuses) an image and returns its path on disk.
    pub async fn fetch_image(&self, url: String, referer: Option<String>) -> Result<String> {
        if url.starts_with(downloads::FILE_SCHEME) {
            return self.downloads.resolve_local(&url);
        }
        self.images.fetch(&url, referer.as_deref()).await
    }

    /// Warms the cache in the background; failures are ignored.
    pub async fn prefetch_images(&self, urls: Vec<String>, referer: Option<String>) {
        let mut tasks = JoinSet::new();
        for url in urls.into_iter().filter(|u| !u.starts_with(downloads::FILE_SCHEME)) {
            let (images, gate, referer) = (self.images.clone(), self.prefetch.clone(), referer.clone());
            tasks.spawn(async move {
                let _permit = gate.acquire_owned().await;
                let _ = images.fetch(&url, referer.as_deref()).await;
            });
        }
        while tasks.join_next().await.is_some() {}
    }

    pub async fn install_extension_from_url(&self, manifest_url: String) -> Result<SourceInfo> {
        self.extensions.install_from_url(&manifest_url).await
    }

    pub async fn fetch_extension_repo(&self, index_url: String) -> Result<Vec<RepoEntry>> {
        self.extensions.fetch_repo(&index_url).await
    }

    /// Plain GET helper, handy for diagnostics from the UI.
    pub async fn ping(&self, url: String) -> Result<u32> {
        let resp = self
            .http
            .execute(net::HttpRequest {
                url,
                ..Default::default()
            })
            .await?;
        Ok(resp.status as u32)
    }
}

async fn refresh_manga(db: Arc<Database>, ext: Arc<ExtensionManager>, manga_id: i64) -> Result<u32> {
    let stored = db.get_manga(manga_id)?;
    let source = ext.get(&stored.info.source_id)?;
    let (details, chapters) = tokio::join!(source.details(&stored.info.url), source.chapters(&stored.info.url));
    // A failing details page must not prevent chapter updates and vice versa,
    // but if both fail we surface the chapter error.
    let chapters = match (chapters, &details) {
        (Ok(c), _) => c,
        (Err(e), _) => return Err(e),
    };
    if let Ok(mut d) = details {
        d.source_id = stored.info.source_id.clone();
        d.url = stored.info.url.clone();
        if d.title.is_empty() {
            d.title = stored.info.title.clone();
        }
        db.upsert_manga(&d)?;
    }
    let new = db.sync_chapters(manga_id, &chapters, now_ms())?;
    db.touch_manga(manga_id, now_ms())?;
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn account_lists_become_library_categories() {
        let dir = tempfile::tempdir().unwrap();
        let core = VelvetCore::new(
            dir.path().join("data").display().to_string(),
            dir.path().join("cache").display().to_string(),
        )
        .unwrap();
        core.install_extension(
            r#"{"id":"t.src","name":"T","lang":"en","base_url":"https://t.test","kind":"js","domains":["t.test","t.example"]}"#.into(),
            b"function popularManga(){return {mangas:[]}}".to_vec(),
        )
        .unwrap();
        let json = r#"{"username":"me","lists":[
            {"name":"Reading","items":[{"url":"/a","title":"A"},{"url":"/b","title":"B"}]},
            {"name":"Favourite","items":[{"url":"/a","title":"ignored"}]}]}"#;
        let first = core.import_account("t.src".into(), json.into()).unwrap();
        assert_eq!((first.added, first.existing, first.lists), (2, 0, 2));
        let again = core.import_account("t.src".into(), json.into()).unwrap();
        assert_eq!((again.added, again.existing), (0, 2));
        assert_eq!(core.library(None).unwrap().len(), 2);
        assert_eq!(core.categories().unwrap().len(), 2);
        assert!(core
            .import_account("t.src".into(), r#"{"error":"not signed in"}"#.into())
            .is_err());

        core.set_source_domain("t.src".into(), Some("https://T.example/x".into()))
            .unwrap();
        assert_eq!(core.sources()[0].base_url, "https://t.example");
        core.set_source_domain("t.src".into(), Some("t.test".into())).unwrap();
        assert_eq!(core.sources()[0].base_url, "https://t.test");
        assert!(core.set_source_domain("t.src".into(), Some("nonsense".into())).is_err());
    }

    #[test]
    fn core_boots_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let core = VelvetCore::new(
            dir.path().join("data").to_string_lossy().into(),
            dir.path().join("cache").to_string_lossy().into(),
        )
        .unwrap();
        assert!(core.sources().is_empty());
        let id = core
            .save_manga(MangaInfo {
                source_id: "s".into(),
                url: "/m".into(),
                title: "T".into(),
                ..Default::default()
            })
            .unwrap();
        core.set_favorite(id, true).unwrap();
        assert_eq!(core.library(None).unwrap().len(), 1);
    }

    use crate::testutil::{serve, MockResponse};

    fn new_core(dir: &std::path::Path) -> Arc<VelvetCore> {
        VelvetCore::new(
            dir.join("data").to_string_lossy().into(),
            dir.join("cache").to_string_lossy().into(),
        )
        .unwrap()
    }

    fn install_js(core: &VelvetCore, id: &str, code: &str) {
        let manifest =
            serde_json::json!({"id": id, "name": id, "lang": "en", "base_url": "https://x.test", "kind": "js"});
        core.install_extension(manifest.to_string(), code.as_bytes().to_vec())
            .unwrap();
    }

    fn favorite(core: &VelvetCore, source: &str, n: u32) -> Vec<i64> {
        (0..n)
            .map(|i| {
                let id = core
                    .save_manga(MangaInfo {
                        source_id: source.into(),
                        url: format!("/m/{i}"),
                        title: format!("T{i}"),
                        ..Default::default()
                    })
                    .unwrap();
                core.set_favorite(id, true).unwrap();
                id
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn library_update_is_exclusive_cancellable_and_detects_offline() {
        let release = Arc::new(AtomicBool::new(false));
        let r = release.clone();
        let server = serve(move |req| {
            if req.path == "/slow" {
                while !r.load(Ordering::SeqCst) {
                    tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(10)));
                }
            }
            MockResponse::status(200, "{}")
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let core = new_core(dir.path());
        install_js(
            &core,
            "slow",
            &format!(
                "function mangaDetails(u) {{ velvet.fetch('{0}/slow'); return {{ url: u, title: 'T' }}; }}
                 function chapterList(u) {{ velvet.fetch('{0}/slow'); return [{{ url: u + '/1', name: 'Chapter 1', number: 1 }}]; }}",
                server.base
            ),
        );
        favorite(&core, "slow", 3);

        let running = core.clone();
        let first = tokio::spawn(async move { running.update_library().await });
        for _ in 0..200 {
            if core.is_library_update_running() && server.count("/slow") >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(core.is_library_update_running());
        // no duplicate updates
        assert!(matches!(core.update_library().await, Err(VelvetError::Busy(_))));
        core.cancel_library_update();
        let summary = first.await.unwrap().unwrap();
        assert!(summary.cancelled && !summary.offline);
        assert!(!core.is_library_update_running());
        assert_eq!(
            core.last_library_update(),
            0,
            "a cancelled run is not a completed update"
        );

        release.store(true, Ordering::SeqCst);
        let summary = core.update_library().await.unwrap();
        assert_eq!(
            (
                summary.updated_manga,
                summary.new_chapters,
                summary.failed,
                summary.cancelled
            ),
            (3, 3, 0, false)
        );
        assert!(core.last_library_update() > 0);

        // no network: reported as offline, not as three broken titles
        install_js(
            &core,
            "dead",
            "function mangaDetails(u) { velvet.fetch('http://127.0.0.1:9/x'); }
                                    function chapterList(u) { velvet.fetch('http://127.0.0.1:9/x'); return []; }",
        );
        let dead = favorite(&core, "dead", 2);
        core.set_favorite(dead[0], true).unwrap();
        for id in core
            .library(None)
            .unwrap()
            .iter()
            .filter(|m| m.source_id == "slow")
            .map(|m| m.id)
        {
            core.set_favorite(id, false).unwrap();
        }
        let summary = core.update_library().await.unwrap();
        assert!(summary.offline && summary.failed == 2, "{summary:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn downloaded_chapters_open_in_the_reader_without_network() {
        let server = serve(|req| MockResponse::status(200, &format!("PAGE{}", req.path))).await;
        let dir = tempfile::tempdir().unwrap();
        let core = new_core(dir.path());
        install_js(
            &core,
            "off",
            &format!("function pageList(u) {{ return ['{0}/p/1', '{0}/p/2']; }}", server.base),
        );
        let manga = core
            .save_manga(MangaInfo {
                source_id: "off".into(),
                url: "/m".into(),
                title: "M".into(),
                ..Default::default()
            })
            .unwrap();
        let ch = vec![ChapterInfo {
            url: "/c/1".into(),
            name: "Ch 1".into(),
            number: 1.0,
            scanlator: None,
            date_upload: 0,
            alt: false,
        }];
        core.db.sync_chapters(manga, &ch, 1).unwrap();
        let chapter = core.chapters(manga).unwrap()[0].id;

        assert_eq!(core.download_chapters(vec![chapter]).unwrap(), 1);
        for _ in 0..200 {
            if core.is_chapter_downloaded(chapter) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(core.is_chapter_downloaded(chapter));
        // the image cache can be wiped - offline files are elsewhere
        core.clear_image_cache().unwrap();
        assert!(core.is_chapter_downloaded(chapter));
        // uninstalling the source and losing the network does not matter either
        let before = server.seen().len();
        core.remove_extension("off".into()).unwrap();
        let list = core.chapter_pages(chapter).await.unwrap();
        assert_eq!(list.pages.len(), 2);
        let path = core
            .fetch_image(list.pages[1].image_url.clone(), list.referer)
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "PAGE/p/2");
        assert_eq!(server.seen().len(), before);
        assert!(core.fetch_image("file:///etc/hosts".into(), None).await.is_err());
        assert!(core.download_storage().unwrap().total_bytes > 0);
        core.downloads_delete_all().unwrap();
        assert!(!core.is_chapter_downloaded(chapter));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn filters_are_cached_validated_and_saved_per_source() {
        let dir = tempfile::tempdir().unwrap();
        let core = new_core(dir.path());
        let code = "function getFilters() { return [{ id: 'genre', name: 'Genre', kind: 'multi_select', options: [{ value: 'a', name: 'A' }] }]; }
                    function searchManga(a) { return { mangas: [{ url: '/x', title: JSON.stringify(a.filters || []) }], has_next: false }; }";
        install_js(&core, "f1", code);
        install_js(&core, "f2", code);
        assert_eq!(core.browse_filters("f1".into()).await.unwrap().len(), 1);
        let pick = |v: &[&str]| {
            vec![FilterSelection {
                id: "genre".into(),
                values: v.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            }]
        };
        core.save_filters("f1".into(), pick(&["a", "bogus"])).unwrap();
        // saved selections are per source
        assert!(core.saved_filters("f2".into()).unwrap().is_empty());
        // None = use the saved selection; unknown option values never reach the extension
        let page = core.search_filtered("f1".into(), "".into(), 1, None).await.unwrap();
        assert!(
            page.mangas[0].title.contains(r#""values":["a"]"#) && !page.mangas[0].title.contains("bogus"),
            "{}",
            page.mangas[0].title
        );
        let page = core.search_filtered("f2".into(), "".into(), 1, None).await.unwrap();
        assert_eq!(page.mangas[0].title, "[]");
        core.reset_filters("f1".into()).unwrap();
        assert!(core.saved_filters("f1".into()).unwrap().is_empty());
    }
}

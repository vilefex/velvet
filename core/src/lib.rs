//! Velvet core.
//!
//! Everything that is not UI lives here: networking, HTML parsing, the image
//! cache, SQLite storage and the extension engine (declarative / QuickJS /
//! Wasm). The public surface is exported to Swift with UniFFI proc-macros.

pub mod cache;
pub mod db;
pub mod error;
pub mod html;
pub mod models;
pub mod net;
pub mod settings;
pub mod source;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Semaphore;
use tokio::task::JoinSet;

pub use error::{Result, VelvetError};
pub use models::*;

use cache::ImageCache;
use db::Database;
use net::HttpClient;
use settings::{Settings, ADULT_KEY};
use source::extensions::ExtensionManager;

uniffi::setup_scaffolding!();

const IMAGE_CACHE_BYTES: u64 = 512 * 1024 * 1024;
const UPDATE_CONCURRENCY: usize = 4;
const PREFETCH_CONCURRENCY: usize = 3;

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
        Ok(Arc::new(Self {
            db,
            http,
            extensions,
            settings,
            images,
            prefetch: Arc::new(Semaphore::new(PREFETCH_CONCURRENCY)),
        }))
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
        self.db.set_progress(chapter_id, last_page, read, now_ms())
    }

    pub fn mark_chapters_read(&self, chapter_ids: Vec<i64>, read: bool) -> Result<()> {
        self.db.mark_read(&chapter_ids, read)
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

    /// Refreshes details and chapter list of a stored manga. Returns the
    /// number of newly discovered chapters.
    pub async fn refresh_manga(&self, manga_id: i64) -> Result<u32> {
        refresh_manga(self.db.clone(), self.extensions.clone(), manga_id).await
    }

    /// Refreshes every favourite (4 at a time).
    pub async fn update_library(&self) -> Result<UpdateSummary> {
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
        while let Some(res) = tasks.join_next().await {
            match res {
                Ok(Ok(new)) => {
                    summary.updated_manga += 1;
                    summary.new_chapters += new;
                }
                _ => summary.failed += 1,
            }
        }
        Ok(summary)
    }

    /// Resolves the page list of a stored chapter.
    pub async fn chapter_pages(&self, chapter_id: i64) -> Result<PageList> {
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
        self.images.fetch(&url, referer.as_deref()).await
    }

    /// Warms the cache in the background; failures are ignored.
    pub async fn prefetch_images(&self, urls: Vec<String>, referer: Option<String>) {
        let mut tasks = JoinSet::new();
        for url in urls {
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
}

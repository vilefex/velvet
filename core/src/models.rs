//! Plain data types crossing the Rust <-> Swift boundary.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MangaStatus {
    #[default]
    Unknown,
    Ongoing,
    Completed,
    Hiatus,
    Cancelled,
}

impl MangaStatus {
    pub fn to_i64(self) -> i64 {
        match self {
            MangaStatus::Unknown => 0,
            MangaStatus::Ongoing => 1,
            MangaStatus::Completed => 2,
            MangaStatus::Hiatus => 3,
            MangaStatus::Cancelled => 4,
        }
    }
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => MangaStatus::Ongoing,
            2 => MangaStatus::Completed,
            3 => MangaStatus::Hiatus,
            4 => MangaStatus::Cancelled,
            _ => MangaStatus::Unknown,
        }
    }
    /// Best-effort mapping of free text found on websites.
    pub fn from_text(text: &str) -> Self {
        let t = text.trim().to_lowercase();
        if t.contains("ongoing") || t.contains("publishing") || t.contains("releasing") {
            MangaStatus::Ongoing
        } else if t.contains("complete") || t.contains("finished") || t.contains("ended") {
            MangaStatus::Completed
        } else if t.contains("hiatus") || t.contains("paused") {
            MangaStatus::Hiatus
        } else if t.contains("cancel") || t.contains("dropped") || t.contains("discontinued") {
            MangaStatus::Cancelled
        } else {
            MangaStatus::Unknown
        }
    }
}

/// A manga as reported by a source (not yet necessarily stored).
#[derive(Debug, Clone, Default, uniffi::Record, Serialize, Deserialize)]
pub struct MangaInfo {
    #[serde(default)]
    pub source_id: String,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub status: MangaStatus,
}

#[derive(Debug, Clone, uniffi::Record, Serialize, Deserialize)]
pub struct ChapterInfo {
    pub url: String,
    pub name: String,
    #[serde(default = "default_number")]
    pub number: f64,
    #[serde(default)]
    pub scanlator: Option<String>,
    /// Unix epoch, milliseconds. `0` when unknown.
    #[serde(default)]
    pub date_upload: i64,
    /// `true` for an alternative translation of a chapter that is already listed
    /// by another translator. Alternatives are hidden unless that translator is
    /// picked in the app, so the default list has one entry per chapter.
    #[serde(default)]
    pub alt: bool,
}

fn default_number() -> f64 {
    -1.0
}

#[derive(Debug, Clone, uniffi::Record, Serialize, Deserialize)]
pub struct PageInfo {
    pub index: u32,
    pub image_url: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PageList {
    pub pages: Vec<PageInfo>,
    /// Value for the `Referer` header when downloading images.
    pub referer: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record, Serialize, Deserialize)]
pub struct MangasPage {
    pub mangas: Vec<MangaInfo>,
    #[serde(default)]
    pub has_next: bool,
}

#[derive(Debug, Clone, uniffi::Record, Serialize, Deserialize)]
pub struct SourceInfo {
    pub id: String,
    pub name: String,
    pub lang: String,
    pub version: u32,
    pub base_url: String,
    /// `declarative`, `js` or `wasm`.
    pub kind: String,
    pub supports_latest: bool,
    /// `base_url` from the manifest; `base_url` follows the domain the user chose.
    pub default_base_url: String,
    /// Mirrors offered in the source settings.
    pub domains: Vec<String>,
    /// Icon of the site, if the manifest names one.
    pub icon_url: Option<String>,
}

/// A link collected from a page opened in the in-app browser.
#[derive(Debug, Clone, Default, uniffi::Record, Serialize, Deserialize)]
pub struct PageLink {
    pub href: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cover_url: Option<String>,
}

/// A title of an account list, ready to be added to the library.
#[derive(Debug, Clone, Default, uniffi::Record, Serialize, Deserialize)]
pub struct ImportItem {
    /// The source's own key of the title.
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct ImportSummary {
    /// Titles newly added to the library.
    pub added: u32,
    /// Titles that were in the library already (they still get the list's category).
    pub existing: u32,
    pub lists: u32,
    /// Account name, when the source reports it.
    pub username: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StoredManga {
    pub id: i64,
    pub info: MangaInfo,
    pub favorite: bool,
    pub date_added: i64,
    pub last_update: i64,
    /// Translator (scanlator) picked for this title; `None` = the source's default.
    pub translator: Option<String>,
}

/// A translator that has chapters for a title, as seen in the stored chapter list.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TranslatorInfo {
    pub name: String,
    pub chapter_count: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StoredChapter {
    pub id: i64,
    pub manga_id: i64,
    pub url: String,
    pub name: String,
    pub number: f64,
    pub scanlator: Option<String>,
    pub date_upload: i64,
    pub read: bool,
    pub bookmark: bool,
    pub last_page_read: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LibraryManga {
    pub id: i64,
    pub source_id: String,
    pub title: String,
    pub cover_url: Option<String>,
    pub unread_count: u32,
    pub total_count: u32,
    /// Epoch millis of the last time a chapter of this manga was read.
    pub last_read_at: i64,
    pub last_update: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HistoryItem {
    pub chapter_id: i64,
    pub manga_id: i64,
    pub manga_title: String,
    pub cover_url: Option<String>,
    pub chapter_name: String,
    pub chapter_number: f64,
    pub read_at: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct UpdateItem {
    pub chapter_id: i64,
    pub manga_id: i64,
    pub manga_title: String,
    pub cover_url: Option<String>,
    pub chapter_name: String,
    pub read: bool,
    pub date_fetch: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LibraryCategory {
    pub id: i64,
    pub name: String,
    pub sort: i32,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct UpdateSummary {
    pub updated_manga: u32,
    pub new_chapters: u32,
    pub failed: u32,
    /// The update was stopped before every title was checked.
    pub cancelled: bool,
    /// Nothing could be checked because the network is unreachable.
    pub offline: bool,
}

/// An entry of a remote extension repository index.
#[derive(Debug, Clone, uniffi::Record, Serialize, Deserialize)]
pub struct RepoEntry {
    pub id: String,
    pub name: String,
    pub lang: String,
    pub version: u32,
    pub manifest_url: String,
}

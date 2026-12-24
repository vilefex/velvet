//! A source described entirely by CSS-selector rules (see `html::extract`).

use std::sync::Arc;

use async_trait::async_trait;
use scraper::Html;
use serde::{Deserialize, Serialize};

use super::{parse_chapter_number, parse_date_ms, Source};
use crate::error::{Result, VelvetError};
use crate::filters::{apply_to_url, Filter, FilterSelection};
use crate::html::{extract, extract_all, parse_selector, resolve_url};
use crate::models::*;
use crate::net::HttpClient;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeclarativeRules {
    /// Path templates; `{page}` (1-based) and `{query}` are substituted.
    pub popular_path: String,
    #[serde(default)]
    pub latest_path: Option<String>,
    pub search_path: String,
    /// Used instead of `search_path` when only filters are selected (no text query).
    #[serde(default)]
    pub filter_path: Option<String>,
    /// Filters offered in Browse; each carries the query parameter it maps to.
    #[serde(default)]
    pub filters: Vec<Filter>,
    pub list: ListRules,
    pub details: DetailRules,
    pub chapters: ChapterRules,
    pub pages: PageRules,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListRules {
    pub item: String,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub cover: Option<String>,
    /// If this selector matches anything there is another page.
    #[serde(default)]
    pub next_page: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DetailRules {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterRules {
    pub item: String,
    #[serde(default)]
    pub name: Option<String>,
    pub url: String,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub scanlator: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageRules {
    pub item: String,
    pub url: String,
}

pub struct DeclarativeSource {
    info: SourceInfo,
    rules: DeclarativeRules,
    http: Arc<HttpClient>,
}

impl DeclarativeSource {
    pub fn new(info: SourceInfo, rules: DeclarativeRules, http: Arc<HttpClient>) -> Self {
        Self { info, rules, http }
    }

    fn build_url(&self, template: &str, page: u32, query: &str) -> String {
        let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        let path = template
            .replace("{page}", &page.to_string())
            .replace("{query}", &encoded);
        resolve_url(&self.info.base_url, &path)
    }

    async fn list_page(&self, url: String) -> Result<MangasPage> {
        let html = self.http.get_text(&url, Some(&self.info.base_url)).await?;
        parse_list(&html, &url, &self.info.id, &self.rules.list)
    }
}

pub fn parse_list(html: &str, page_url: &str, source_id: &str, rules: &ListRules) -> Result<MangasPage> {
    let doc = Html::parse_document(html);
    let item_sel = parse_selector(&rules.item)?;
    let mut mangas = Vec::new();
    for el in doc.select(&item_sel) {
        let (Some(title), Some(href)) = (extract(el, &rules.title), extract(el, &rules.url)) else {
            continue;
        };
        mangas.push(MangaInfo {
            source_id: source_id.to_string(),
            url: resolve_url(page_url, &href),
            title,
            cover_url: rules
                .cover
                .as_deref()
                .and_then(|s| extract(el, s))
                .map(|c| resolve_url(page_url, &c)),
            ..Default::default()
        });
    }
    let has_next = match &rules.next_page {
        Some(sel) => doc.select(&parse_selector(sel)?).next().is_some(),
        None => false,
    };
    Ok(MangasPage { mangas, has_next })
}

pub fn parse_details(html: &str, page_url: &str, source_id: &str, rules: &DetailRules) -> MangaInfo {
    let doc = Html::parse_document(html);
    let root = doc.root_element();
    let field = |spec: &Option<String>| spec.as_deref().and_then(|s| extract(root, s));
    MangaInfo {
        source_id: source_id.to_string(),
        url: page_url.to_string(),
        title: field(&rules.title).unwrap_or_default(),
        cover_url: field(&rules.cover).map(|c| resolve_url(page_url, &c)),
        author: field(&rules.author),
        artist: field(&rules.artist),
        description: field(&rules.description),
        genres: rules
            .genres
            .as_deref()
            .map(|s| extract_all(root, s))
            .unwrap_or_default(),
        status: field(&rules.status)
            .map(|s| MangaStatus::from_text(&s))
            .unwrap_or_default(),
    }
}

pub fn parse_chapters(html: &str, page_url: &str, rules: &ChapterRules) -> Result<Vec<ChapterInfo>> {
    let doc = Html::parse_document(html);
    let item_sel = parse_selector(&rules.item)?;
    let mut out = Vec::new();
    for el in doc.select(&item_sel) {
        let Some(href) = extract(el, &rules.url) else {
            continue;
        };
        let name = rules
            .name
            .as_deref()
            .and_then(|s| extract(el, s))
            .unwrap_or_else(|| crate::html::element_text(el));
        out.push(ChapterInfo {
            url: resolve_url(page_url, &href),
            number: parse_chapter_number(&name),
            name,
            scanlator: rules.scanlator.as_deref().and_then(|s| extract(el, s)),
            date_upload: rules
                .date
                .as_deref()
                .and_then(|s| extract(el, s))
                .map(|d| parse_date_ms(&d))
                .unwrap_or(0),
            alt: false,
        });
    }
    Ok(out)
}

pub fn parse_pages(html: &str, page_url: &str, rules: &PageRules) -> Result<Vec<PageInfo>> {
    let doc = Html::parse_document(html);
    let item_sel = parse_selector(&rules.item)?;
    Ok(doc
        .select(&item_sel)
        .filter_map(|el| extract(el, &rules.url))
        .enumerate()
        .map(|(i, u)| PageInfo {
            index: i as u32,
            image_url: resolve_url(page_url, &u),
        })
        .collect())
}

#[async_trait]
impl Source for DeclarativeSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
    }

    async fn popular(&self, page: u32) -> Result<MangasPage> {
        self.list_page(self.build_url(&self.rules.popular_path, page, "")).await
    }

    async fn latest(&self, page: u32) -> Result<MangasPage> {
        match &self.rules.latest_path {
            Some(p) => self.list_page(self.build_url(p, page, "")).await,
            None => Err(VelvetError::Extension("source has no latest listing".into())),
        }
    }

    async fn search(&self, query: &str, page: u32) -> Result<MangasPage> {
        self.list_page(self.build_url(&self.rules.search_path, page, query))
            .await
    }

    async fn filters(&self) -> Result<Vec<Filter>> {
        Ok(self.rules.filters.clone())
    }

    async fn search_filtered(&self, query: &str, page: u32, selections: &[FilterSelection]) -> Result<MangasPage> {
        if selections.is_empty() || self.rules.filters.is_empty() {
            return self.search(query, page).await;
        }
        let template = match (&self.rules.filter_path, query.is_empty()) {
            (Some(p), true) => p,
            _ => &self.rules.search_path,
        };
        let url = apply_to_url(&self.build_url(template, page, query), &self.rules.filters, selections);
        self.list_page(url).await
    }

    async fn details(&self, url: &str) -> Result<MangaInfo> {
        let html = self.http.get_text(url, Some(&self.info.base_url)).await?;
        Ok(parse_details(&html, url, &self.info.id, &self.rules.details))
    }

    async fn chapters(&self, url: &str) -> Result<Vec<ChapterInfo>> {
        let html = self.http.get_text(url, Some(&self.info.base_url)).await?;
        parse_chapters(&html, url, &self.rules.chapters)
    }

    async fn pages(&self, chapter_url: &str) -> Result<Vec<PageInfo>> {
        let html = self.http.get_text(chapter_url, Some(&self.info.base_url)).await?;
        parse_pages(&html, chapter_url, &self.rules.pages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"<div class="grid">
        <div class="card"><a class="t" href="/m/1">Alpha</a><img src="/c/1.jpg"></div>
        <div class="card"><a class="t" href="/m/2">Beta</a><img src="/c/2.jpg"></div>
        <a class="next" href="?page=2">next</a></div>"#;

    #[test]
    fn parses_listing() {
        let rules = ListRules {
            item: ".card".into(),
            title: "a.t".into(),
            url: "a.t@href".into(),
            cover: Some("img@src".into()),
            next_page: Some("a.next".into()),
        };
        let page = parse_list(LIST, "https://site.test/popular", "s", &rules).unwrap();
        assert_eq!(page.mangas.len(), 2);
        assert_eq!(page.mangas[0].url, "https://site.test/m/1");
        assert_eq!(page.mangas[1].cover_url.as_deref(), Some("https://site.test/c/2.jpg"));
        assert!(page.has_next);
    }

    #[test]
    fn parses_chapters_and_pages() {
        let html = r#"<ul><li><a href="/r/2">Chapter 2</a><span class="d">2024-01-01</span></li>
                          <li><a href="/r/1">Chapter 1</a><span class="d">2023-12-31</span></li></ul>"#;
        let rules = ChapterRules {
            item: "li".into(),
            name: Some("a".into()),
            url: "a@href".into(),
            date: Some(".d".into()),
            scanlator: None,
        };
        let ch = parse_chapters(html, "https://site.test/m/1", &rules).unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].number, 2.0);
        assert_eq!(ch[0].date_upload, 1_704_067_200_000);

        let pages = parse_pages(
            r#"<div class="r"><img data-src="/p/1.jpg"><img data-src="/p/2.jpg"></div>"#,
            "https://site.test/r/1",
            &PageRules {
                item: ".r img".into(),
                url: "@data-src".into(),
            },
        )
        .unwrap();
        assert_eq!(pages[1].image_url, "https://site.test/p/2.jpg");
        assert_eq!(pages[1].index, 1);
    }

    #[tokio::test]
    async fn filters_are_sent_to_the_site_and_legacy_manifests_still_parse() {
        use crate::filters::{FilterKind, FilterOption};
        use crate::testutil::{serve, MockResponse};

        let server = serve(|r| {
            assert!(r.path.starts_with("/search"), "{}", r.path);
            MockResponse::status(200, r#"<div class="card"><a class="t" href="/m/1">Hit</a></div>"#)
        })
        .await;
        let list = ListRules {
            item: ".card".into(),
            title: "a.t".into(),
            url: "a.t@href".into(),
            cover: None,
            next_page: None,
        };
        let json = serde_json::json!({
            "popular_path": "/p", "search_path": "/search?q={query}&page={page}", "filter_path": "/search?page={page}",
            "filters": [{ "id": "genre", "name": "Genre", "kind": "multi_select", "param": "genre",
                          "options": [{ "value": "a", "name": "A" }, { "value": "b", "name": "B" }] }],
            "list": list, "details": {}, "chapters": { "item": "li", "url": "a@href" }, "pages": { "item": "img", "url": "@src" }
        });
        let rules: DeclarativeRules = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(rules.filters[0].kind, FilterKind::MultiSelect);
        assert_eq!(
            rules.filters[0].options[1],
            FilterOption {
                value: "b".into(),
                name: "B".into()
            }
        );
        let info = SourceInfo {
            id: "d".into(),
            name: "D".into(),
            lang: "en".into(),
            version: 1,
            base_url: server.base.clone(),
            kind: "declarative".into(),
            supports_latest: false,
            default_base_url: "https://x.test".into(),
            domains: Vec::new(),
            icon_url: None,
        };
        let http = Arc::new(HttpClient::new(std::time::Duration::ZERO).unwrap());
        let source = DeclarativeSource::new(info, rules, http);
        let sel = FilterSelection {
            id: "genre".into(),
            values: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        let page = source.search_filtered("", 2, &[sel]).await.unwrap();
        assert_eq!(page.mangas[0].title, "Hit");
        assert_eq!(server.seen()[0].path, "/search?page=2&genre=a&genre=b");

        // manifests written before filters existed deserialize and have none
        let mut legacy = json;
        legacy.as_object_mut().unwrap().remove("filters");
        legacy.as_object_mut().unwrap().remove("filter_path");
        let rules: DeclarativeRules = serde_json::from_value(legacy).unwrap();
        assert!(rules.filters.is_empty() && rules.filter_path.is_none());
    }
}

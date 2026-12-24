//! Glue between the [`Source`] trait and sandboxed script engines (JS / Wasm).
//!
//! Engines are synchronous and run on Tokio's blocking pool. Each call gets a
//! fresh sandbox instance, so extensions cannot leak state between calls.

use std::sync::Arc;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::runtime::Handle;

use super::Source;
use crate::domain::{self, Rewrite};
use crate::error::{Result, VelvetError};
use crate::filters::{Filter, FilterSelection};
use crate::models::*;
use crate::net::{HttpClient, HttpRequest};
use crate::settings::Settings;

/// Capabilities handed to a running script.
#[derive(Clone)]
pub struct Host {
    pub http: Arc<HttpClient>,
    pub handle: Handle,
    pub settings: Arc<Settings>,
    /// Set when the user chose another domain for the source.
    pub rewrite: Option<Rewrite>,
}

impl Host {
    /// Executes a JSON-encoded [`HttpRequest`], returning a JSON-encoded
    /// response (`{"error": "..."}` on failure). Blocks the calling thread.
    pub fn fetch(&self, request_json: &str) -> String {
        let result: Result<String> = (|| {
            let mut req: HttpRequest = serde_json::from_str(request_json)?;
            if let Some(rw) = &self.rewrite {
                req.url = rw.forward(&req.url);
                for (name, value) in req.headers.iter_mut() {
                    if name.eq_ignore_ascii_case("origin") || name.eq_ignore_ascii_case("referer") {
                        *value = rw.forward(value);
                    }
                }
            }
            let mut resp = self.handle.block_on(self.http.execute(req))?;
            if let Some(rw) = &self.rewrite {
                resp.url = rw.restore(&resp.url);
            }
            Ok(serde_json::to_string(&resp)?)
        })();
        result.unwrap_or_else(|e| json!({ "error": e.to_string() }).to_string())
    }
}

pub trait ScriptEngine: Send + Sync {
    /// Calls `method` with JSON `args` and returns the JSON result.
    fn call(&self, method: &str, args: &Value, host: &Host) -> Result<String>;
}

pub struct ScriptSource {
    info: SourceInfo,
    engine: Arc<dyn ScriptEngine>,
    http: Arc<HttpClient>,
    settings: Arc<Settings>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawPage {
    Url(String),
    Obj { image_url: String },
}

impl ScriptSource {
    pub fn new(
        info: SourceInfo,
        engine: Arc<dyn ScriptEngine>,
        http: Arc<HttpClient>,
        settings: Arc<Settings>,
    ) -> Self {
        Self {
            info,
            engine,
            http,
            settings,
        }
    }

    fn rewrite(&self) -> Option<Rewrite> {
        let chosen = self.settings.get(&domain::setting_key(&self.info.id))?;
        Rewrite::new(&self.info.default_base_url, &self.info.domains, &chosen)
    }

    async fn invoke<T: DeserializeOwned + Send + 'static>(&self, method: &'static str, args: Value) -> Result<T> {
        let engine = self.engine.clone();
        let host = Host {
            http: self.http.clone(),
            handle: Handle::current(),
            settings: self.settings.clone(),
            rewrite: self.rewrite(),
        };
        let raw = tokio::task::spawn_blocking(move || engine.call(method, &args, &host))
            .await
            .map_err(|e| VelvetError::Extension(format!("extension task failed: {e}")))??;
        serde_json::from_str(&raw).map_err(|e| VelvetError::Extension(format!("`{method}` returned invalid data: {e}")))
    }

    fn tag(&self, mut page: MangasPage) -> MangasPage {
        let rw = self.rewrite();
        for m in &mut page.mangas {
            m.source_id = self.info.id.clone();
            localize(rw.as_ref(), m);
        }
        page
    }
}

/// Keeps the title's key on the manifest's host and loads its cover from the chosen one.
fn localize(rw: Option<&Rewrite>, m: &mut MangaInfo) {
    if let Some(rw) = rw {
        m.url = rw.restore(&m.url);
        m.cover_url = m.cover_url.take().map(|c| rw.forward(&c));
    }
}

#[async_trait]
impl Source for ScriptSource {
    fn info(&self) -> SourceInfo {
        let mut info = self.info.clone();
        if let Some(rw) = self.rewrite() {
            info.base_url = rw.forward(&info.base_url);
        }
        info
    }

    async fn account_script(&self) -> Result<Option<String>> {
        Ok(self
            .invoke::<Option<String>>("accountScript", Value::Null)
            .await
            .unwrap_or_default())
    }

    async fn resolve_links(&self, links: &[PageLink]) -> Result<Vec<ImportItem>> {
        let mut items: Vec<ImportItem> = self.invoke("parseLinks", json!(links)).await?;
        let rw = self.rewrite();
        for item in &mut items {
            if let Some(rw) = &rw {
                item.url = rw.restore(&item.url);
                item.cover_url = item.cover_url.take().map(|c| rw.forward(&c));
            }
        }
        Ok(items)
    }

    async fn popular(&self, page: u32) -> Result<MangasPage> {
        Ok(self.tag(self.invoke("popularManga", json!(page)).await?))
    }

    async fn latest(&self, page: u32) -> Result<MangasPage> {
        Ok(self.tag(self.invoke("latestUpdates", json!(page)).await?))
    }

    async fn search(&self, query: &str, page: u32) -> Result<MangasPage> {
        Ok(self.tag(
            self.invoke("searchManga", json!({ "query": query, "page": page }))
                .await?,
        ))
    }

    async fn filters(&self) -> Result<Vec<Filter>> {
        // An extension without `getFilters` (every extension written before filters existed) simply
        // has no filters; so does one whose guest cannot answer the call.
        Ok(self
            .invoke::<Vec<Filter>>("getFilters", Value::Null)
            .await
            .unwrap_or_default())
    }

    async fn search_filtered(&self, query: &str, page: u32, filters: &[FilterSelection]) -> Result<MangasPage> {
        if filters.is_empty() {
            return self.search(query, page).await;
        }
        Ok(self.tag(
            self.invoke(
                "searchManga",
                json!({ "query": query, "page": page, "filters": filters }),
            )
            .await?,
        ))
    }

    async fn details(&self, url: &str) -> Result<MangaInfo> {
        let mut m: MangaInfo = self.invoke("mangaDetails", json!(url)).await?;
        m.source_id = self.info.id.clone();
        localize(self.rewrite().as_ref(), &mut m);
        if m.url.is_empty() {
            m.url = url.to_string();
        }
        Ok(m)
    }

    async fn chapters(&self, url: &str) -> Result<Vec<ChapterInfo>> {
        let mut chapters: Vec<ChapterInfo> = self.invoke("chapterList", json!(url)).await?;
        if let Some(rw) = self.rewrite() {
            for c in &mut chapters {
                c.url = rw.restore(&c.url);
            }
        }
        Ok(chapters)
    }

    async fn pages(&self, chapter_url: &str) -> Result<Vec<PageInfo>> {
        let raw: Vec<RawPage> = self.invoke("pageList", json!(chapter_url)).await?;
        Ok(raw
            .into_iter()
            .enumerate()
            .map(|(i, p)| PageInfo {
                index: i as u32,
                image_url: match p {
                    RawPage::Url(u) => u,
                    RawPage::Obj { image_url } => image_url,
                },
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::filters::{FilterKind, FilterSelection};
    use crate::source::js::JsEngine;

    fn source(code: &str) -> ScriptSource {
        let info = SourceInfo {
            id: "t".into(),
            name: "T".into(),
            lang: "en".into(),
            version: 1,
            base_url: "https://t.test".into(),
            kind: "js".into(),
            supports_latest: false,
            default_base_url: "https://x.test".into(),
            domains: Vec::new(),
            icon_url: None,
        };
        ScriptSource::new(
            info,
            Arc::new(JsEngine::new(code.into()).unwrap()),
            Arc::new(HttpClient::new(Duration::ZERO).unwrap()),
            Arc::new(crate::settings::Settings::default()),
        )
    }

    const WITH_FILTERS: &str = r#"
        function getFilters() {
          return [
            { id: 'genre', name: 'Genre', kind: 'tri_state', options: [{ value: 'a', name: 'A' }, { value: 'b', name: 'B' }] },
            { id: 'order', name: 'Order', kind: 'sort', options: [{ value: 'rating', name: 'Rating' }], default_value: 'rating' }
          ];
        }
        function searchManga(args) {
          return { mangas: [{ url: '/x', title: JSON.stringify(args.filters || null) + '|' + args.query }], has_next: false };
        }"#;

    #[tokio::test(flavor = "multi_thread")]
    async fn extension_filters_reach_search() {
        let s = source(WITH_FILTERS);
        let filters = s.filters().await.unwrap();
        assert_eq!(filters.len(), 2);
        assert_eq!(filters[0].kind, FilterKind::TriState);
        assert_eq!(filters[1].default_value.as_deref(), Some("rating"));

        let sel = FilterSelection {
            id: "genre".into(),
            values: vec!["a".into()],
            excluded: vec!["b".into()],
            ascending: false,
        };
        let page = s.search_filtered("berserk", 1, &[sel]).await.unwrap();
        let title = &page.mangas[0].title;
        assert!(
            title.contains(r#""id":"genre""#) && title.contains(r#""excluded":["b"]"#) && title.ends_with("|berserk"),
            "{title}"
        );
        // without selections the extension gets exactly the arguments it always got
        let page = s.search_filtered("q", 1, &[]).await.unwrap();
        assert_eq!(page.mangas[0].title, "null|q");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn extensions_without_filters_keep_working() {
        let legacy = source(
            "function searchManga(a) { return { mangas: [{ url: '/l', title: 'legacy ' + a.query }], has_next: false }; }",
        );
        assert!(legacy.filters().await.unwrap().is_empty());
        let sel = FilterSelection {
            id: "genre".into(),
            values: vec!["a".into()],
            ..Default::default()
        };
        // a legacy extension still answers a filtered search (it ignores the unknown key)
        let page = legacy.search_filtered("x", 1, &[sel]).await.unwrap();
        assert_eq!(page.mangas[0].title, "legacy x");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn links_are_resolved_and_merged() {
        let s = source(
            "function linkToUrl(href) { var m = /\\/manga\\/([a-z]+)$/.exec(href); return m ? '/manga/' + m[1] : null; }",
        );
        let link = |href: &str, title: &str| PageLink {
            href: href.into(),
            title: title.into(),
            cover_url: None,
        };
        let items = s
            .resolve_links(&[
                link("https://x.test/manga/abc", ""),
                link("https://x.test/about", "About"),
                link("https://x.test/manga/abc", "Abc"),
            ])
            .await
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].url.as_str(), items[0].title.as_str()), ("/manga/abc", "Abc"));
        assert!(s.account_script().await.unwrap().is_none());
    }
}

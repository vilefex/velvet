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
use crate::error::{Result, VelvetError};
use crate::models::*;
use crate::net::{HttpClient, HttpRequest};
use crate::settings::Settings;

/// Capabilities handed to a running script.
#[derive(Clone)]
pub struct Host {
    pub http: Arc<HttpClient>,
    pub handle: Handle,
    pub settings: Arc<Settings>,
}

impl Host {
    /// Executes a JSON-encoded [`HttpRequest`], returning a JSON-encoded
    /// response (`{"error": "..."}` on failure). Blocks the calling thread.
    pub fn fetch(&self, request_json: &str) -> String {
        let result: Result<String> = (|| {
            let req: HttpRequest = serde_json::from_str(request_json)?;
            let resp = self.handle.block_on(self.http.execute(req))?;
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

    async fn invoke<T: DeserializeOwned + Send + 'static>(&self, method: &'static str, args: Value) -> Result<T> {
        let engine = self.engine.clone();
        let host = Host {
            http: self.http.clone(),
            handle: Handle::current(),
            settings: self.settings.clone(),
        };
        let raw = tokio::task::spawn_blocking(move || engine.call(method, &args, &host))
            .await
            .map_err(|e| VelvetError::Extension(format!("extension task failed: {e}")))??;
        serde_json::from_str(&raw).map_err(|e| VelvetError::Extension(format!("`{method}` returned invalid data: {e}")))
    }

    fn tag(&self, mut page: MangasPage) -> MangasPage {
        for m in &mut page.mangas {
            m.source_id = self.info.id.clone();
        }
        page
    }
}

#[async_trait]
impl Source for ScriptSource {
    fn info(&self) -> SourceInfo {
        self.info.clone()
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

    async fn details(&self, url: &str) -> Result<MangaInfo> {
        let mut m: MangaInfo = self.invoke("mangaDetails", json!(url)).await?;
        m.source_id = self.info.id.clone();
        if m.url.is_empty() {
            m.url = url.to_string();
        }
        Ok(m)
    }

    async fn chapters(&self, url: &str) -> Result<Vec<ChapterInfo>> {
        self.invoke("chapterList", json!(url)).await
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

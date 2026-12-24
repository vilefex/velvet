//! Installs, persists and loads extensions.
//!
//! On disk: `<dir>/<id>/manifest.json` plus `payload.bin` for JS / Wasm.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use super::declarative::{DeclarativeRules, DeclarativeSource};
use super::js::JsEngine;
use super::script::ScriptSource;
use super::wasm::WasmEngine;
use super::Source;
use crate::error::{Result, VelvetError};
use crate::html::resolve_url;
use crate::models::{RepoEntry, SourceInfo};
use crate::net::HttpClient;
use crate::settings::Settings;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub lang: String,
    #[serde(default = "one")]
    pub version: u32,
    pub base_url: String,
    /// `declarative`, `js` or `wasm`.
    pub kind: String,
    /// URL (relative to the manifest) of the script / module for `js` and `wasm`.
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub declarative: Option<DeclarativeRules>,
    #[serde(default = "yes")]
    pub supports_latest: bool,
    /// Alternative domains the user can switch to.
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub icon: Option<String>,
}

fn one() -> u32 {
    1
}
fn yes() -> bool {
    true
}

pub struct ExtensionManager {
    dir: PathBuf,
    http: Arc<HttpClient>,
    settings: Arc<Settings>,
    sources: RwLock<HashMap<String, Arc<dyn Source>>>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
        && !id.starts_with('.')
}

impl ExtensionManager {
    pub fn new(dir: PathBuf, http: Arc<HttpClient>, settings: Arc<Settings>) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let manager = Self {
            dir,
            http,
            settings,
            sources: RwLock::new(HashMap::new()),
        };
        manager.load_all();
        Ok(manager)
    }

    /// Loads installed extensions; broken ones are skipped, never fatal.
    fn load_all(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(text) = std::fs::read_to_string(path.join("manifest.json")) else {
                continue;
            };
            let payload = std::fs::read(path.join("payload.bin")).unwrap_or_default();
            if let Ok(manifest) = serde_json::from_str::<Manifest>(&text) {
                if let Ok(source) = self.build(&manifest, &payload) {
                    self.sources
                        .write()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(manifest.id.clone(), source);
                }
            }
        }
    }

    fn build(&self, m: &Manifest, payload: &[u8]) -> Result<Arc<dyn Source>> {
        if !valid_id(&m.id) {
            return Err(VelvetError::Extension(format!("invalid extension id `{}`", m.id)));
        }
        let info = SourceInfo {
            id: m.id.clone(),
            name: m.name.clone(),
            lang: m.lang.clone(),
            version: m.version,
            base_url: m.base_url.clone(),
            kind: m.kind.clone(),
            supports_latest: m.supports_latest,
            default_base_url: m.base_url.clone(),
            domains: m.domains.clone(),
            icon_url: m.icon.clone(),
        };
        match m.kind.as_str() {
            "declarative" => {
                let rules = m
                    .declarative
                    .clone()
                    .ok_or_else(|| VelvetError::Extension("declarative manifest lacks `declarative` rules".into()))?;
                Ok(Arc::new(DeclarativeSource::new(info, rules, self.http.clone())))
            }
            "js" => {
                let code = String::from_utf8(payload.to_vec())
                    .map_err(|_| VelvetError::Extension("script is not valid UTF-8".into()))?;
                Ok(Arc::new(ScriptSource::new(
                    info,
                    Arc::new(JsEngine::new(code)?),
                    self.http.clone(),
                    self.settings.clone(),
                )))
            }
            "wasm" => Ok(Arc::new(ScriptSource::new(
                info,
                Arc::new(WasmEngine::new(payload)?),
                self.http.clone(),
                self.settings.clone(),
            ))),
            other => Err(VelvetError::Extension(format!("unknown extension kind `{other}`"))),
        }
    }

    pub fn install(&self, manifest_json: &str, payload: &[u8]) -> Result<SourceInfo> {
        let manifest: Manifest = serde_json::from_str(manifest_json)
            .map_err(|e| VelvetError::Extension(format!("invalid manifest: {e}")))?;
        // Build first so a broken extension never replaces a working one.
        let source = self.build(&manifest, payload)?;
        let dir = self.dir.join(&manifest.id);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("manifest.json"), manifest_json)?;
        std::fs::write(dir.join("payload.bin"), payload)?;
        let info = source.info();
        self.sources
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(manifest.id, source);
        Ok(info)
    }

    pub async fn install_from_url(&self, manifest_url: &str) -> Result<SourceInfo> {
        let text = self.http.get_text(manifest_url, None).await?;
        let manifest: Manifest =
            serde_json::from_str(&text).map_err(|e| VelvetError::Extension(format!("invalid manifest: {e}")))?;
        let payload = match (manifest.kind.as_str(), &manifest.entry) {
            ("js" | "wasm", Some(entry)) => self.http.get_bytes(&resolve_url(manifest_url, entry)).await?,
            ("js" | "wasm", None) => {
                return Err(VelvetError::Extension("manifest lacks `entry`".into()));
            }
            _ => Vec::new(),
        };
        self.install(&text, &payload)
    }

    pub async fn fetch_repo(&self, index_url: &str) -> Result<Vec<RepoEntry>> {
        let text = self.http.get_text(index_url, None).await?;
        let mut entries: Vec<RepoEntry> = serde_json::from_str(&text)
            .map_err(|e| VelvetError::Extension(format!("invalid repository index: {e}")))?;
        for e in &mut entries {
            e.manifest_url = resolve_url(index_url, &e.manifest_url);
        }
        Ok(entries)
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        if !valid_id(id) {
            return Err(VelvetError::NotFound(id.to_string()));
        }
        self.sources.write().unwrap_or_else(|p| p.into_inner()).remove(id);
        let dir = self.dir.join(id);
        if dir.exists() {
            std::fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    pub fn list(&self) -> Vec<SourceInfo> {
        let mut list: Vec<SourceInfo> = self
            .sources
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .map(|s| s.info())
            .collect();
        list.sort_by_key(|s| s.name.to_lowercase());
        list
    }

    pub fn get(&self, id: &str) -> Result<Arc<dyn Source>> {
        self.sources
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(id)
            .cloned()
            .ok_or_else(|| VelvetError::NotFound(format!("source `{id}`")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn manager(dir: &std::path::Path) -> ExtensionManager {
        ExtensionManager::new(
            dir.to_path_buf(),
            Arc::new(HttpClient::new(Duration::ZERO).unwrap()),
            Arc::new(Settings::default()),
        )
        .unwrap()
    }

    const MANIFEST: &str = r#"{"id":"demo.js","name":"Demo","lang":"en","base_url":"https://x.test","kind":"js"}"#;

    #[test]
    fn install_persist_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let m = manager(dir.path());
        let info = m
            .install(MANIFEST, b"function popularManga(){return {mangas:[]}}")
            .unwrap();
        assert_eq!(info.id, "demo.js");
        assert_eq!(m.list().len(), 1);

        // reload from disk
        let m2 = manager(dir.path());
        assert_eq!(m2.list().len(), 1);
        m2.remove("demo.js").unwrap();
        assert!(m2.get("demo.js").is_err());
        assert_eq!(manager(dir.path()).list().len(), 0);
    }

    #[test]
    fn rejects_bad_ids_and_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let m = manager(dir.path());
        let evil = MANIFEST.replace("demo.js", "../evil");
        assert!(m.install(&evil, b"").is_err());
        assert!(m.install(MANIFEST, b"function (").is_err());
        assert!(m.remove("../x").is_err());
    }
}

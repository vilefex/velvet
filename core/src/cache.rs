//! Content-addressed on-disk cache for page images and covers.
//!
//! Swift decodes straight from the returned file path with ImageIO, which
//! avoids copying megabytes of image data across the FFI boundary.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

use crate::error::Result;
use crate::net::HttpClient;

pub struct ImageCache {
    dir: PathBuf,
    max_bytes: u64,
    http: Arc<HttpClient>,
    /// Downloads in flight, so the same URL is never fetched twice concurrently.
    inflight: Mutex<HashMap<String, broadcast::Sender<Option<String>>>>,
}

impl ImageCache {
    pub fn new(dir: PathBuf, max_bytes: u64, http: Arc<HttpClient>) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            max_bytes,
            http,
            inflight: Mutex::new(HashMap::new()),
        })
    }

    pub fn path_for(&self, url: &str) -> PathBuf {
        let digest = Sha256::digest(url.as_bytes());
        let name: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        self.dir.join(name)
    }

    /// Returns the local path of the image, downloading it if necessary.
    pub async fn fetch(&self, url: &str, referer: Option<&str>) -> Result<String> {
        let path = self.path_for(url);
        if path.exists() {
            touch(&path);
            return Ok(path.to_string_lossy().into_owned());
        }

        // Join an in-flight download if there is one.
        let waiter = {
            let mut inflight = self.inflight.lock().unwrap_or_else(|p| p.into_inner());
            match inflight.get(url) {
                Some(tx) => Some(tx.subscribe()),
                None => {
                    let (tx, _rx) = broadcast::channel(1);
                    inflight.insert(url.to_string(), tx);
                    None
                }
            }
        };
        if let Some(mut rx) = waiter {
            if let Ok(Some(p)) = rx.recv().await {
                return Ok(p);
            }
            if path.exists() {
                return Ok(path.to_string_lossy().into_owned());
            }
            return self.http_download(url, referer, &path).await;
        }

        let result = self.http_download(url, referer, &path).await;
        let tx = self.inflight.lock().unwrap_or_else(|p| p.into_inner()).remove(url);
        if let Some(tx) = tx {
            let _ = tx.send(result.as_ref().ok().cloned());
        }
        result
    }

    async fn http_download(&self, url: &str, referer: Option<&str>, path: &Path) -> Result<String> {
        self.http.download(url, referer, path).await?;
        let dir = self.dir.clone();
        let max = self.max_bytes;
        tokio::task::spawn_blocking(move || trim(&dir, max));
        Ok(path.to_string_lossy().into_owned())
    }

    pub fn clear(&self) -> Result<()> {
        for entry in std::fs::read_dir(&self.dir)?.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
        Ok(())
    }

    pub fn size_bytes(&self) -> u64 {
        dir_entries(&self.dir).iter().map(|e| e.1).sum()
    }
}

fn touch(path: &Path) {
    if let Ok(f) = std::fs::File::options().write(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
}

fn dir_entries(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let md = e.metadata().ok()?;
                    md.is_file()
                        .then(|| (e.path(), md.len(), md.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Least-recently-used eviction down to 80 % of the limit.
fn trim(dir: &Path, max_bytes: u64) {
    let mut entries = dir_entries(dir);
    let mut total: u64 = entries.iter().map(|e| e.1).sum();
    if total <= max_bytes {
        return;
    }
    let target = max_bytes / 10 * 8;
    entries.sort_by_key(|e| e.2);
    for (path, len, _) in entries {
        if total <= target {
            break;
        }
        if path.extension().is_some_and(|e| e == "part") {
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn trim_evicts_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..5u8 {
            let p = dir.path().join(format!("f{i}"));
            std::fs::write(&p, vec![0u8; 100]).unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1000 + i as u64))
                .unwrap();
        }
        trim(dir.path(), 300);
        assert!(!dir.path().join("f0").exists());
        assert!(dir.path().join("f4").exists());
        assert!(dir_entries(dir.path()).iter().map(|e| e.1).sum::<u64>() <= 300);
    }

    #[test]
    fn path_is_stable_hash() {
        let dir = tempfile::tempdir().unwrap();
        let http = Arc::new(HttpClient::new(Duration::ZERO).unwrap());
        let cache = ImageCache::new(dir.path().to_path_buf(), 1 << 20, http).unwrap();
        assert_eq!(cache.path_for("https://a/b.jpg"), cache.path_for("https://a/b.jpg"));
        assert_ne!(cache.path_for("https://a/b.jpg"), cache.path_for("https://a/c.jpg"));
    }
}

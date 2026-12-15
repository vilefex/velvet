//! HTTP client with per-host rate limiting, shared by sources and the image loader.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use crate::error::{Result, VelvetError};

pub const USER_AGENT: &str =
    "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1 Velvet/0.1";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HttpRequest {
    pub url: String,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

pub struct HttpClient {
    client: reqwest::Client,
    next_slot: Mutex<HashMap<String, Instant>>,
    min_interval: Duration,
}

impl HttpClient {
    pub fn new(min_interval: Duration) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .pool_idle_timeout(Duration::from_secs(90))
            .build()?;
        Ok(Self {
            client,
            next_slot: Mutex::new(HashMap::new()),
            min_interval,
        })
    }

    /// Waits until the host is allowed to receive another request.
    async fn throttle(&self, url: &str) {
        if self.min_interval.is_zero() {
            return;
        }
        let Ok(parsed) = url::Url::parse(url) else {
            return;
        };
        let host = parsed.host_str().unwrap_or_default().to_string();
        let wait = {
            let mut slots = self.next_slot.lock().unwrap_or_else(|p| p.into_inner());
            let now = Instant::now();
            let slot = slots.get(&host).copied().unwrap_or(now).max(now);
            slots.insert(host, slot + self.min_interval);
            slot.saturating_duration_since(now)
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }

    pub async fn execute(&self, req: HttpRequest) -> Result<HttpResponse> {
        self.throttle(&req.url).await;
        let method = req
            .method
            .as_deref()
            .unwrap_or("GET")
            .to_uppercase()
            .parse::<reqwest::Method>()
            .map_err(|e| VelvetError::Network(e.to_string()))?;
        let mut builder = self.client.request(method, &req.url);
        for (k, v) in &req.headers {
            builder = builder.header(k, v);
        }
        if let Some(body) = req.body {
            builder = builder.body(body);
        }
        let resp = builder.send().await?;
        let status = resp.status().as_u16();
        let url = resp.url().to_string();
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), v.to_string())))
            .collect();
        let body = resp.text().await?;
        Ok(HttpResponse {
            status,
            url,
            headers,
            body,
        })
    }

    /// GET returning the body, failing for non-2xx statuses.
    pub async fn get_text(&self, url: &str, referer: Option<&str>) -> Result<String> {
        let mut headers = HashMap::new();
        if let Some(r) = referer {
            headers.insert("Referer".to_string(), r.to_string());
        }
        let resp = self
            .execute(HttpRequest {
                url: url.to_string(),
                headers,
                ..Default::default()
            })
            .await?;
        if !(200..300).contains(&resp.status) {
            return Err(VelvetError::Network(format!("HTTP {} for {}", resp.status, url)));
        }
        Ok(resp.body)
    }

    /// Streams a response body to `dest` (written to a temp file, then renamed).
    pub async fn download(&self, url: &str, referer: Option<&str>, dest: &Path) -> Result<()> {
        self.throttle(url).await;
        let mut builder = self.client.get(url);
        if let Some(r) = referer {
            builder = builder.header("Referer", r);
        }
        let resp = builder.send().await?;
        if !resp.status().is_success() {
            return Err(VelvetError::Network(format!(
                "HTTP {} for {}",
                resp.status().as_u16(),
                url
            )));
        }
        let tmp = dest.with_extension("part");
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut stream = resp.bytes_stream();
        let result: Result<()> = async {
            while let Some(chunk) = stream.next().await {
                file.write_all(&chunk?).await?;
            }
            file.flush().await?;
            Ok(())
        }
        .await;
        if let Err(e) = result {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        tokio::fs::rename(&tmp, dest).await?;
        Ok(())
    }
}

impl HttpClient {
    /// GET returning raw bytes (used to download extension payloads).
    pub async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        self.throttle(url).await;
        let resp = self.client.get(url).send().await?;
        if !resp.status().is_success() {
            return Err(VelvetError::Network(format!(
                "HTTP {} for {}",
                resp.status().as_u16(),
                url
            )));
        }
        Ok(resp.bytes().await?.to_vec())
    }
}

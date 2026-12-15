//! HTTP client with per-host rate limiting, shared by sources and the image loader.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use crate::error::{Result, VelvetError};

/// Default `User-Agent`: a plain mobile Safari. Unknown tokens such as "Velvet/0.1" make
/// several anti-bot filters (DDoS-Guard, Cloudflare rules) reject the request.
pub const USER_AGENT: &str =
    "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";

/// MangaDex (API *and* the cover/page CDN) bounces browser User-Agents to a bot
/// challenge, so requests to it identify as a plain API client instead.
pub const API_USER_AGENT: &str = "Velvet/0.1 (+https://github.com/vilefex/velvet)";

const ACCEPT_HTML: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
const ACCEPT_IMAGE: &str = "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8";
const ACCEPT_LANGUAGE: &str = "ru-RU,ru;q=0.9,en-US;q=0.8,en;q=0.7";

/// Hosts that must be contacted with [`API_USER_AGENT`].
pub fn needs_api_user_agent(url: &str) -> bool {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| {
            h == "mangadex.org"
                || h.ends_with(".mangadex.org")
                || h == "mangadex.network"
                || h.ends_with(".mangadex.network")
        })
}

/// InkStory serves its page images XOR-obfuscated with a repeating key; the file
/// name (a UUID) carries an `x` at index 14 when that is the case.
const INKSTORY_IMAGE_HOST: &str = "static.inuko.me";
const INKSTORY_IMAGE_KEY: &[u8] = b"UySkp0BzPhwlvP2V";

pub fn xor_key_for(url: &str) -> Option<&'static [u8]> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.host_str()? != INKSTORY_IMAGE_HOST {
        return None;
    }
    let file = parsed.path_segments()?.next_back()?;
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    (stem.len() == 36 && stem.as_bytes()[14] == b'x').then_some(INKSTORY_IMAGE_KEY)
}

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
    /// Last-resort client for flaky networks: HTTP/1.1 only and a fresh connection per request.
    fallback: reqwest::Client,
    jar: std::sync::Arc<reqwest::cookie::Jar>,
    next_slot: Mutex<HashMap<String, Instant>>,
    min_interval: Duration,
}

/// Builds a client sharing `jar`. `conservative` = HTTP/1.1 only, no connection reuse.
fn build_client(jar: &std::sync::Arc<reqwest::cookie::Jar>, conservative: bool) -> Result<reqwest::Client> {
    let mut defaults = reqwest::header::HeaderMap::new();
    defaults.insert(
        reqwest::header::ACCEPT,
        reqwest::header::HeaderValue::from_static(ACCEPT_HTML),
    );
    defaults.insert(
        reqwest::header::ACCEPT_LANGUAGE,
        reqwest::header::HeaderValue::from_static(ACCEPT_LANGUAGE),
    );
    let mut builder = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .default_headers(defaults)
        // Anti-bot cookies (DDoS-Guard, Anubis, DLE guard) and CSRF sessions
        // must survive between the requests of one extension call and the next.
        .cookie_provider(jar.clone())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .tcp_keepalive(Some(Duration::from_secs(30)));
    builder = if conservative {
        builder.http1_only().pool_max_idle_per_host(0)
    } else {
        // Keep-alive connections silently die while the app is in the background (iOS drops the
        // sockets). A short idle timeout means we rarely try to reuse a dead one.
        builder.pool_idle_timeout(Duration::from_secs(20))
    };
    Ok(builder.build()?)
}

/// Whether a failed attempt is worth repeating on a fresh connection.
fn retryable(e: &reqwest::Error, idempotent: bool) -> bool {
    // Timeouts are not repeated: they already cost the full timeout and would triple the wait.
    if e.is_builder() || e.is_redirect() || e.is_status() || e.is_decode() || e.is_timeout() {
        return false;
    }
    // A non-idempotent request may only be repeated when it provably never reached the server.
    e.is_connect() || (idempotent && (e.is_request() || e.is_body()))
}

const ATTEMPTS: u32 = 3;

impl HttpClient {
    pub fn new(min_interval: Duration) -> Result<Self> {
        let jar = std::sync::Arc::new(reqwest::cookie::Jar::default());
        let client = build_client(&jar, false)?;
        let fallback = build_client(&jar, true)?;
        Ok(Self {
            client,
            fallback,
            jar,
            next_slot: Mutex::new(HashMap::new()),
            min_interval,
        })
    }

    /// Sends a request, retrying transient network failures (stale keep-alive connections,
    /// resets, handshake hiccups). The last attempt uses the conservative HTTP/1.1 client.
    async fn send(
        &self,
        idempotent: bool,
        build: impl Fn(&reqwest::Client) -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let client = if attempt >= ATTEMPTS {
                &self.fallback
            } else {
                &self.client
            };
            match build(client).send().await {
                Ok(resp) => return Ok(resp),
                Err(e) if attempt < ATTEMPTS && retryable(&e, idempotent) => {
                    tokio::time::sleep(Duration::from_millis(250 * u64::from(attempt))).await;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Stores a cookie (`name=value; Domain=...; Path=/`) for `url`. Used to hand the cookies
    /// obtained in the in-app browser (anti-bot checks) over to the extensions' HTTP client.
    pub fn add_cookie(&self, url: &str, cookie: &str) -> Result<()> {
        let parsed = url::Url::parse(url).map_err(|e| VelvetError::Network(e.to_string()))?;
        self.jar.add_cookie_str(cookie, &parsed);
        Ok(())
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
        let api_ua =
            needs_api_user_agent(&req.url) && !req.headers.keys().any(|k| k.eq_ignore_ascii_case("user-agent"));
        let idempotent = matches!(
            method,
            reqwest::Method::GET | reqwest::Method::HEAD | reqwest::Method::OPTIONS
        );
        let resp = self
            .send(idempotent, |client| {
                let mut builder = client.request(method.clone(), &req.url);
                for (k, v) in &req.headers {
                    builder = builder.header(k, v);
                }
                if api_ua {
                    builder = builder.header(reqwest::header::USER_AGENT, API_USER_AGENT);
                }
                if let Some(body) = &req.body {
                    builder = builder.body(body.clone());
                }
                builder
            })
            .await?;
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
        // Image CDNs are not rate limited (a grid of covers must not queue up behind a 250 ms
        // per-host delay), so unlike `execute` this path skips `throttle`.
        let resp = self
            .send(true, |client| {
                let mut builder = client.get(url).header(reqwest::header::ACCEPT, ACCEPT_IMAGE);
                if let Some(r) = referer {
                    builder = builder.header("Referer", r);
                }
                if needs_api_user_agent(url) {
                    builder = builder.header(reqwest::header::USER_AGENT, API_USER_AGENT);
                }
                builder
            })
            .await?;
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
        let xor = xor_key_for(url);
        let result: Result<()> = async {
            let mut offset = 0usize;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                match xor {
                    Some(key) => {
                        let mut buf = chunk.to_vec();
                        for (i, b) in buf.iter_mut().enumerate() {
                            *b ^= key[(offset + i) % key.len()];
                        }
                        offset += buf.len();
                        file.write_all(&buf).await?;
                    }
                    None => file.write_all(&chunk).await?,
                }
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
        let resp = self
            .send(true, |client| {
                let mut builder = client.get(url);
                if needs_api_user_agent(url) {
                    builder = builder.header(reqwest::header::USER_AGENT, API_USER_AGENT);
                }
                builder
            })
            .await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mangadex_hosts_use_the_api_user_agent() {
        assert!(needs_api_user_agent(
            "https://uploads.mangadex.org/covers/a/b.jpg.512.jpg"
        ));
        assert!(needs_api_user_agent("https://api.mangadex.org/manga"));
        assert!(needs_api_user_agent(
            "https://abc.xyz.mangadex.network:443/data/h/1.png"
        ));
        assert!(!needs_api_user_agent("https://mangalib.me/"));
        assert!(!needs_api_user_agent("https://notmangadex.org/"));
    }

    #[test]
    fn inkstory_images_are_detected_and_decoded_with_the_cyclic_key() {
        let hit = "https://static.inuko.me/chapters/37ec6a2a/dff94600-0c3d-xb6d-965c-e22b3a0a06e0.jpeg";
        let key = xor_key_for(hit).expect("obfuscated");
        // the first bytes of a JPEG, obfuscated the way the site does it
        let plain = [0xffu8, 0xd8, 0xff, 0xdb];
        let cipher: Vec<u8> = plain.iter().enumerate().map(|(i, b)| b ^ key[i % key.len()]).collect();
        assert_eq!(cipher, [0xaa, 0xa1, 0xac, 0xb0]);
        assert!(xor_key_for("https://static.inuko.me/chapters/x/dff94600-0c3d-4b6d-965c-e22b3a0a06e0.jpeg").is_none());
        assert!(xor_key_for("https://example.org/dff94600-0c3d-xb6d-965c-e22b3a0a06e0.jpeg").is_none());
    }
}

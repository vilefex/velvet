//! Helpers shared by the tracker implementations.

use std::collections::HashMap;

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{Result, VelvetError};
use crate::net::{HttpClient, HttpRequest};

pub const TRACKER_USER_AGENT: &str = "Velvet/0.1 (+https://github.com/vilefex/velvet)";

pub fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Random URL-safe string made of RFC 7636 "unreserved" characters.
pub fn random_token(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut bytes = vec![0u8; len];
    getrandom::getrandom(&mut bytes).expect("system randomness");
    bytes.iter().map(|b| CHARS[*b as usize % CHARS.len()] as char).collect()
}

/// PKCE `S256` challenge of a verifier.
pub fn pkce_s256(verifier: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Query and fragment parameters of an OAuth callback URL.
pub fn callback_params(callback: &str) -> Result<HashMap<String, String>> {
    let url = url::Url::parse(callback).map_err(|e| VelvetError::Auth(format!("invalid callback URL: {e}")))?;
    let mut map: HashMap<String, String> = HashMap::new();
    if let Some(fragment) = url.fragment() {
        for (k, v) in url::form_urlencoded::parse(fragment.as_bytes()) {
            map.insert(k.into_owned(), v.into_owned());
        }
    }
    for (k, v) in url.query_pairs() {
        map.insert(k.into_owned(), v.into_owned());
    }
    Ok(map)
}

pub fn form(pairs: &[(&str, &str)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

pub fn enc(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// Result of an API call.
pub struct Reply {
    pub status: u16,
    pub text: String,
}

impl Reply {
    pub fn json(&self) -> Result<Value> {
        if self.text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&self.text).map_err(|e| VelvetError::Parse(format!("unexpected tracker response: {e}")))
    }
}

/// Maps an HTTP status to an error: 401/403 → `Auth`, 404 is returned to the caller,
/// everything else ≥ 400 → `Network`.
pub fn check(reply: Reply) -> Result<Reply> {
    match reply.status {
        200..=299 | 404 => Ok(reply),
        401 | 403 => Err(VelvetError::Auth(format!(
            "HTTP {} {}",
            reply.status,
            snippet(&reply.text)
        ))),
        429 => Err(VelvetError::Network(
            "rate limited by the tracker (HTTP 429), try again later".into(),
        )),
        s => Err(VelvetError::Network(format!("HTTP {s} {}", snippet(&reply.text)))),
    }
}

pub async fn send(
    http: &HttpClient,
    method: &str,
    url: &str,
    headers: &[(&str, String)],
    body: Option<String>,
) -> Result<Reply> {
    check(send_raw(http, method, url, headers, body).await?)
}

/// Executes one request without interpreting the status.
pub async fn send_raw(
    http: &HttpClient,
    method: &str,
    url: &str,
    headers: &[(&str, String)],
    body: Option<String>,
) -> Result<Reply> {
    let mut map: HashMap<String, String> = headers.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
    map.entry("User-Agent".into())
        .or_insert_with(|| TRACKER_USER_AGENT.into());
    map.entry("Accept".into()).or_insert_with(|| "application/json".into());
    let resp = http
        .execute(HttpRequest {
            url: url.to_string(),
            method: Some(method.to_string()),
            headers: map,
            body,
        })
        .await?;
    Ok(Reply {
        status: resp.status,
        text: resp.body,
    })
}

pub fn snippet(text: &str) -> String {
    let t: String = text.chars().take(160).collect();
    t.trim().to_string()
}

pub fn str_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn opt_str(v: &Value) -> Option<String> {
    let s = str_of(v);
    (!s.is_empty()).then_some(s)
}

/// Strips HTML tags / entities from a description.
pub fn plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .trim()
        .to_string()
}

pub fn normalize_title(t: &str) -> String {
    t.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_rfc7636_example() {
        assert_eq!(
            pkce_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(random_token(64).len(), 64);
        assert_ne!(random_token(32), random_token(32));
    }

    #[test]
    fn callback_params_read_query_and_fragment() {
        let p = callback_params("velvet://auth/anilist#access_token=abc&expires_in=3600").unwrap();
        assert_eq!(p["access_token"], "abc");
        let p = callback_params("velvet://auth/mal?code=x%20y&state=s").unwrap();
        assert_eq!((p["code"].as_str(), p["state"].as_str()), ("x y", "s"));
    }

    #[test]
    fn titles_normalize() {
        assert_eq!(normalize_title("Berserk!"), normalize_title("berserk"));
    }
}

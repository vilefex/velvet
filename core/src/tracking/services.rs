//! API clients of the supported tracking services.
//!
//! Every client talks to the service's documented HTTP API:
//!
//! | service | sign-in | API |
//! |---|---|---|
//! | MangaBaka | OAuth 2.0 code + PKCE (S256), refresh token | REST `/v1/my/library` |
//! | MyAnimeList | OAuth 2.0 code + PKCE (plain), refresh token | REST `/v2/manga` |
//! | AniList | OAuth 2.0 implicit grant (token in the fragment) | GraphQL |
//! | Kitsu | kitsu.app web sign-in → its OAuth session (no code flow exists), refresh token | JSON:API `/edge` |
//! | MangaUpdates | website sign-in → session JWT (`Bearer`) | REST `/v1` |
//! | Shikimori | OAuth 2.0 code, refresh token | REST `/api`, `/api/v2/user_rates` |
//! | Bangumi | OAuth 2.0 code, refresh token | REST `/v0` |
//! | Hikka | `reference` hand-over + client secret | REST `api.hikka.io` |

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use super::util::{self, enc, form, now_s, opt_str, plain_text, send, send_raw, str_of};
use super::{
    ClientConfig, EntryUpdate, LoginInput, RemoteEntry, Session, TrackSearchResult, TrackStatus, Tracker,
    TrackerAuthKind,
};
use crate::error::{Result, VelvetError};
use crate::net::HttpClient;

/// Base URLs of every service (overridable so tests can talk to a local server).
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub mangabaka_site: String,
    pub mangabaka_api: String,
    pub mal_auth: String,
    pub mal_api: String,
    pub anilist_site: String,
    pub anilist_api: String,
    pub kitsu: String,
    pub mangaupdates: String,
    pub shikimori: String,
    pub bangumi_site: String,
    pub bangumi_api: String,
    pub hikka_site: String,
    pub hikka_api: String,
}

impl Endpoints {
    pub fn production() -> Self {
        Self {
            mangabaka_site: "https://mangabaka.org".into(),
            mangabaka_api: "https://api.mangabaka.org".into(),
            mal_auth: "https://myanimelist.net".into(),
            mal_api: "https://api.myanimelist.net".into(),
            anilist_site: "https://anilist.co".into(),
            anilist_api: "https://graphql.anilist.co".into(),
            kitsu: "https://kitsu.io/api".into(),
            mangaupdates: "https://api.mangaupdates.com".into(),
            shikimori: "https://shikimori.io".into(),
            bangumi_site: "https://bgm.tv".into(),
            bangumi_api: "https://api.bgm.tv".into(),
            hikka_site: "https://hikka.io".into(),
            hikka_api: "https://api.hikka.io".into(),
        }
    }

    /// Every service below its own path of `base` (tests).
    pub fn under(base: &str) -> Self {
        let p = |name: &str| format!("{base}/{name}");
        Self {
            mangabaka_site: p("mangabaka"),
            mangabaka_api: p("mangabaka-api"),
            mal_auth: p("mal"),
            mal_api: p("mal-api"),
            anilist_site: p("anilist"),
            anilist_api: p("anilist-api"),
            kitsu: p("kitsu"),
            mangaupdates: p("mu"),
            shikimori: p("shikimori"),
            bangumi_site: p("bangumi"),
            bangumi_api: p("bangumi-api"),
            hikka_site: p("hikka"),
            hikka_api: p("hikka-api"),
        }
    }
}

pub fn all(http: Arc<HttpClient>, ep: &Endpoints) -> Vec<Arc<dyn Tracker>> {
    vec![
        Arc::new(MangaBaka::new(http.clone(), ep)),
        Arc::new(MyAnimeList::new(http.clone(), ep)),
        Arc::new(AniList::new(http.clone(), ep)),
        Arc::new(Kitsu::new(http.clone(), ep)),
        Arc::new(MangaUpdates::new(http.clone(), ep)),
        Arc::new(Shikimori::new(http.clone(), ep)),
        Arc::new(Bangumi::new(http.clone(), ep)),
        Arc::new(Hikka::new(http, ep)),
    ]
}

// ------------------------------------------------------------------ shared helpers

fn bearer(s: &Session) -> Vec<(&'static str, String)> {
    vec![("Authorization", format!("Bearer {}", s.access_token))]
}

fn json_headers(mut h: Vec<(&'static str, String)>) -> Vec<(&'static str, String)> {
    h.push(("Content-Type", "application/json".into()));
    h
}

fn authorize(base: &str, params: &[(&str, &str)]) -> Result<String> {
    Ok(format!("{base}?{}", form(params)))
}

/// POSTs to an OAuth token endpoint. 400/401 mean the grant (code, refresh token, password) was rejected.
async fn token_request(http: &HttpClient, url: &str, pairs: &[(&str, &str)]) -> Result<Value> {
    let reply = send_raw(
        http,
        "POST",
        url,
        &[("Content-Type", "application/x-www-form-urlencoded".into())],
        Some(form(pairs)),
    )
    .await?;
    match reply.status {
        200..=299 => reply.json(),
        400 | 401 | 403 => {
            let v = reply.json().unwrap_or(Value::Null);
            let detail = opt_str(&v["error_description"])
                .or_else(|| opt_str(&v["error"]))
                .or_else(|| opt_str(&v["message"]))
                .unwrap_or_else(|| util::snippet(&reply.text));
            Err(VelvetError::Auth(format!("sign-in rejected: {detail}")))
        }
        _ => util::check(reply).map(|_| Value::Null),
    }
}

/// Token request of a service whose token endpoint needs the application's client secret.
///
/// The secret is never part of the app. Without a configured `token_proxy` the request goes to
/// the service as is (a client configured by hand, tests); with one it goes to Velvet's token
/// broker (`server/token-broker`), which adds the secret server-side and relays the answer.
async fn token_request_cfg(
    http: &HttpClient,
    cfg: &ClientConfig,
    service: &str,
    url: &str,
    pairs: &[(&str, &str)],
) -> Result<Value> {
    if cfg.token_proxy.is_empty() {
        return token_request(http, url, pairs).await;
    }
    let proxied = format!("{}/{service}/token", cfg.token_proxy.trim_end_matches('/'));
    let pairs: Vec<(&str, &str)> = pairs.iter().copied().filter(|(k, _)| *k != "client_secret").collect();
    token_request(http, &proxied, &pairs).await
}

/// Session from a standard OAuth token response (`expires_in` seconds or absolute `expires_at`).
fn oauth_session(v: &Value) -> Result<Session> {
    let access =
        opt_str(&v["access_token"]).ok_or_else(|| VelvetError::Auth("token response has no access_token".into()))?;
    let expires_at = if let Some(at) = v["expires_at"].as_i64() {
        at
    } else if let Some(secs) = v["expires_in"].as_i64() {
        now_s() + secs
    } else {
        0
    };
    Ok(Session {
        access_token: access,
        refresh_token: opt_str(&v["refresh_token"]),
        expires_at,
        ..Default::default()
    })
}

fn score10(raw: f64, scale: f64) -> f64 {
    (raw / scale * 10.0 * 10.0).round() / 10.0
}

fn entry(status: TrackStatus, progress: f64, score: f64) -> RemoteEntry {
    RemoteEntry {
        entry_id: None,
        status,
        progress,
        score,
        total_chapters: 0,
        title: String::new(),
        url: None,
        raw: None,
    }
}

/// What a push returns: the data we sent plus identity details of the previous state.
fn written(existing: Option<&RemoteEntry>, u: &EntryUpdate, entry_id: Option<String>) -> RemoteEntry {
    let mut e = entry(u.status, u.progress, u.score);
    e.entry_id = entry_id.or_else(|| existing.and_then(|x| x.entry_id.clone()));
    if let Some(x) = existing {
        e.total_chapters = x.total_chapters;
        e.title = x.title.clone();
        e.url = x.url.clone();
        e.raw = x.raw.clone();
    }
    e
}

// ------------------------------------------------------------------------ MangaBaka

pub struct MangaBaka {
    http: Arc<HttpClient>,
    site: String,
    api: String,
}

impl MangaBaka {
    pub fn new(http: Arc<HttpClient>, ep: &Endpoints) -> Self {
        Self {
            http,
            site: ep.mangabaka_site.clone(),
            api: ep.mangabaka_api.clone(),
        }
    }

    /// Personal access tokens (`mb-...`, created on the website) go into `x-api-key`, OAuth tokens are bearers.
    fn auth(s: &Session) -> Vec<(&'static str, String)> {
        if s.access_token.starts_with("mb-") {
            vec![("x-api-key", s.access_token.clone())]
        } else {
            bearer(s)
        }
    }

    fn status_to(s: TrackStatus) -> &'static str {
        match s {
            TrackStatus::Reading => "reading",
            TrackStatus::Completed => "completed",
            TrackStatus::OnHold => "paused",
            TrackStatus::Dropped => "dropped",
            TrackStatus::PlanToRead => "plan_to_read",
            TrackStatus::Rereading => "rereading",
        }
    }

    fn status_from(s: &str) -> TrackStatus {
        match s {
            "completed" => TrackStatus::Completed,
            "paused" => TrackStatus::OnHold,
            "dropped" => TrackStatus::Dropped,
            "plan_to_read" | "considering" => TrackStatus::PlanToRead,
            "rereading" => TrackStatus::Rereading,
            _ => TrackStatus::Reading,
        }
    }

    fn title_of(item: &Value) -> String {
        let titles = item["titles"].as_array().cloned().unwrap_or_default();
        for lang in ["en", "ja-Latn", "ja", "ko-Latn", "ko", "zh-Latn", "zh"] {
            let best =
                titles
                    .iter()
                    .filter(|t| t["language"] == lang)
                    .min_by_key(|t| if t["is_primary"] == true { 0 } else { 1 });
            if let Some(t) = best {
                return str_of(&t["title"]);
            }
        }
        titles
            .first()
            .map(|t| str_of(&t["title"]))
            .or_else(|| opt_str(&item["title"]))
            .unwrap_or_default()
    }

    fn result_of(&self, item: &Value) -> TrackSearchResult {
        let id = str_of(&item["id"]);
        TrackSearchResult {
            url: Some(format!("{}/{id}", self.site)),
            remote_id: id,
            title: Self::title_of(item),
            cover_url: opt_str(&item["cover"]["x250"]["x1"]),
            summary: opt_str(&item["description"]).map(|d| plain_text(&d)),
            total_chapters: if matches!(item["status"].as_str(), Some("completed") | Some("cancelled")) {
                str_of(&item["total_chapters"]).parse::<f64>().unwrap_or(0.0) as u32
            } else {
                0
            },
            publishing_status: opt_str(&item["status"]),
        }
    }
}

#[async_trait]
impl Tracker for MangaBaka {
    fn id(&self) -> &'static str {
        "mangabaka"
    }
    fn name(&self) -> &'static str {
        "MangaBaka"
    }
    fn auth_kind(&self) -> TrackerAuthKind {
        TrackerAuthKind::OAuthCode
    }
    fn web_login_url(&self) -> Option<String> {
        Some(format!("{}/login", self.site))
    }
    fn authorize_url(&self, cfg: &ClientConfig, redirect: &str, state: &str, verifier: &str) -> Result<String> {
        authorize(
            &format!("{}/auth/oauth2/authorize", self.site),
            &[
                ("client_id", &cfg.client_id),
                ("response_type", "code"),
                ("code_challenge", &util::pkce_s256(verifier)),
                ("code_challenge_method", "S256"),
                ("scope", "openid profile library.read library.write offline_access"),
                ("redirect_uri", redirect),
                ("state", state),
            ],
        )
    }
    async fn login(&self, cfg: &ClientConfig, input: &LoginInput) -> Result<Session> {
        // Web sign-in: the app minted a personal access token (`mb-...`) with the website session.
        if let Some(token) = input.token.clone() {
            let mut session = Session {
                access_token: token,
                ..Default::default()
            };
            let r = send_raw(
                &self.http,
                "GET",
                &format!("{}/v1/my/profile", self.api),
                &Self::auth(&session),
                None,
            )
            .await?;
            if matches!(r.status, 401 | 403) {
                return Err(VelvetError::Auth("MangaBaka rejected the access token".into()));
            }
            let profile = util::check(r)?.json()?["data"].clone();
            session.user_id = str_of(&profile["id"]);
            session.username = opt_str(&profile["preferred_username"])
                .or_else(|| opt_str(&profile["nickname"]))
                .or_else(|| opt_str(&profile["username"]))
                .unwrap_or_else(|| session.user_id.clone());
            return Ok(session);
        }
        let code = input
            .code
            .clone()
            .ok_or_else(|| VelvetError::Auth("no authorization code".into()))?;
        let v = token_request(
            &self.http,
            &format!("{}/auth/oauth2/token", self.site),
            &[
                ("client_id", &cfg.client_id),
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", &input.verifier),
                ("code_challenge_method", "S256"),
                ("redirect_uri", &input.redirect_uri),
            ],
        )
        .await?;
        let mut session = oauth_session(&v)?;
        let r = send(
            &self.http,
            "GET",
            &format!("{}/v1/my/profile", self.api),
            &Self::auth(&session),
            None,
        )
        .await?;
        let profile = r.json()?["data"].clone();
        session.user_id = str_of(&profile["id"]);
        session.username = opt_str(&profile["preferred_username"])
            .or_else(|| opt_str(&profile["nickname"]))
            .unwrap_or_else(|| session.user_id.clone());
        Ok(session)
    }
    async fn refresh(&self, cfg: &ClientConfig, s: &Session) -> Result<Session> {
        let rt = s
            .refresh_token
            .clone()
            .ok_or_else(|| VelvetError::Auth("no refresh token".into()))?;
        let v = token_request(
            &self.http,
            &format!("{}/auth/oauth2/token", self.site),
            &[
                ("client_id", &cfg.client_id),
                ("grant_type", "refresh_token"),
                ("refresh_token", &rt),
            ],
        )
        .await?;
        oauth_session(&v)
    }
    async fn search(&self, s: &Session, query: &str) -> Result<Vec<TrackSearchResult>> {
        let url = format!("{}/v1/series/search?q={}&type_not=novel", self.api, enc(query));
        let v = send(&self.http, "GET", &url, &Self::auth(s), None).await?.json()?;
        Ok(v["data"]
            .as_array()
            .map(|a| a.iter().map(|i| self.result_of(i)).collect())
            .unwrap_or_default())
    }
    async fn fetch(&self, s: &Session, id: &str) -> Result<Option<RemoteEntry>> {
        let r = send(
            &self.http,
            "GET",
            &format!("{}/v1/my/library/{id}", self.api),
            &Self::auth(s),
            None,
        )
        .await?;
        let data = r.json()?["data"].clone();
        // A series that is not on the list may answer 200 with a placeholder without an id.
        if r.status == 404 || data.is_null() || data["id"].is_null() {
            return Ok(None);
        }
        let details = send(
            &self.http,
            "GET",
            &format!("{}/v1/series/{id}", self.api),
            &Self::auth(s),
            None,
        )
        .await?;
        let item = details.json()?["data"].clone();
        let found = self.result_of(&item);
        let mut e = entry(
            Self::status_from(data["state"].as_str().unwrap_or("reading")),
            data["progress_chapter"].as_f64().unwrap_or(0.0).floor(),
            score10(data["rating"].as_f64().unwrap_or(0.0), 100.0),
        );
        e.total_chapters = found.total_chapters;
        e.title = found.title;
        e.url = found.url;
        e.entry_id = Some(str_of(&data["id"]));
        Ok(Some(e))
    }
    async fn push(
        &self,
        s: &Session,
        id: &str,
        existing: Option<&RemoteEntry>,
        u: &EntryUpdate,
    ) -> Result<RemoteEntry> {
        let rating = (u.score * 10.0).round() as i64;
        let body = json!({
            "state": Self::status_to(u.status),
            "progress_chapter": u.progress,
            "rating": if rating > 0 { json!(rating) } else { Value::Null },
        });
        let method = if existing.is_some() { "PUT" } else { "POST" };
        send(
            &self.http,
            method,
            &format!("{}/v1/my/library/{id}", self.api),
            &json_headers(Self::auth(s)),
            Some(body.to_string()),
        )
        .await?;
        Ok(written(existing, u, None))
    }
}

// ------------------------------------------------------------------------ MyAnimeList

pub struct MyAnimeList {
    http: Arc<HttpClient>,
    auth: String,
    api: String,
}

impl MyAnimeList {
    pub fn new(http: Arc<HttpClient>, ep: &Endpoints) -> Self {
        Self {
            http,
            auth: ep.mal_auth.clone(),
            api: ep.mal_api.clone(),
        }
    }

    fn status_to(s: TrackStatus) -> &'static str {
        match s {
            TrackStatus::Reading | TrackStatus::Rereading => "reading",
            TrackStatus::Completed => "completed",
            TrackStatus::OnHold => "on_hold",
            TrackStatus::Dropped => "dropped",
            TrackStatus::PlanToRead => "plan_to_read",
        }
    }

    fn token_form<'a>(cfg: &'a ClientConfig, mut pairs: Vec<(&'a str, &'a str)>) -> Vec<(&'a str, &'a str)> {
        pairs.push(("client_id", &cfg.client_id));
        if !cfg.client_secret.is_empty() {
            pairs.push(("client_secret", &cfg.client_secret));
        }
        pairs
    }

    fn node_result(node: &Value) -> TrackSearchResult {
        let id = str_of(&node["id"]);
        TrackSearchResult {
            url: Some(format!("https://myanimelist.net/manga/{id}")),
            remote_id: id,
            title: str_of(&node["title"]),
            cover_url: opt_str(&node["main_picture"]["large"]).or_else(|| opt_str(&node["main_picture"]["medium"])),
            summary: opt_str(&node["synopsis"]),
            total_chapters: node["num_chapters"].as_u64().unwrap_or(0) as u32,
            publishing_status: opt_str(&node["status"]),
        }
    }
}

#[async_trait]
impl Tracker for MyAnimeList {
    fn id(&self) -> &'static str {
        "myanimelist"
    }
    fn name(&self) -> &'static str {
        "MyAnimeList"
    }
    fn auth_kind(&self) -> TrackerAuthKind {
        TrackerAuthKind::OAuthCode
    }
    /// Without a registered application the user creates one on myanimelist.net (Profile → API) while signed in.
    fn provision_url(&self) -> Option<String> {
        Some(format!("{}/login.php?from=%2Fapiconfig", self.auth))
    }
    fn authorize_url(&self, cfg: &ClientConfig, redirect: &str, state: &str, verifier: &str) -> Result<String> {
        // MAL only supports the `plain` PKCE method: the challenge is the verifier itself.
        authorize(
            &format!("{}/v1/oauth2/authorize", self.auth),
            &[
                ("response_type", "code"),
                ("client_id", &cfg.client_id),
                ("code_challenge", verifier),
                ("code_challenge_method", "plain"),
                ("redirect_uri", redirect),
                ("state", state),
            ],
        )
    }
    async fn login(&self, cfg: &ClientConfig, input: &LoginInput) -> Result<Session> {
        let code = input
            .code
            .clone()
            .ok_or_else(|| VelvetError::Auth("no authorization code".into()))?;
        let pairs = Self::token_form(
            cfg,
            vec![
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", &input.verifier),
                ("redirect_uri", &input.redirect_uri),
            ],
        );
        let v = token_request(&self.http, &format!("{}/v1/oauth2/token", self.auth), &pairs).await?;
        let mut session = oauth_session(&v)?;
        let me = send(
            &self.http,
            "GET",
            &format!("{}/v2/users/@me", self.api),
            &bearer(&session),
            None,
        )
        .await?
        .json()?;
        session.user_id = str_of(&me["id"]);
        session.username = str_of(&me["name"]);
        Ok(session)
    }
    async fn refresh(&self, cfg: &ClientConfig, s: &Session) -> Result<Session> {
        let rt = s
            .refresh_token
            .clone()
            .ok_or_else(|| VelvetError::Auth("no refresh token".into()))?;
        let pairs = Self::token_form(cfg, vec![("grant_type", "refresh_token"), ("refresh_token", &rt)]);
        oauth_session(&token_request(&self.http, &format!("{}/v1/oauth2/token", self.auth), &pairs).await?)
    }
    async fn search(&self, s: &Session, query: &str) -> Result<Vec<TrackSearchResult>> {
        let url = format!(
            "{}/v2/manga?q={}&limit=25&nsfw=true&fields=num_chapters,synopsis,main_picture,status",
            self.api,
            enc(query)
        );
        let v = send(&self.http, "GET", &url, &bearer(s), None).await?.json()?;
        Ok(v["data"]
            .as_array()
            .map(|a| a.iter().map(|i| Self::node_result(&i["node"])).collect())
            .unwrap_or_default())
    }
    async fn fetch(&self, s: &Session, id: &str) -> Result<Option<RemoteEntry>> {
        let url = format!("{}/v2/manga/{id}?fields=my_list_status,num_chapters,title", self.api);
        let r = send(&self.http, "GET", &url, &bearer(s), None).await?;
        if r.status == 404 {
            return Ok(None);
        }
        let v = r.json()?;
        let list = &v["my_list_status"];
        if list.is_null() {
            return Ok(None);
        }
        let status = match list["status"].as_str().unwrap_or("reading") {
            "completed" => TrackStatus::Completed,
            "on_hold" => TrackStatus::OnHold,
            "dropped" => TrackStatus::Dropped,
            "plan_to_read" => TrackStatus::PlanToRead,
            _ if list["is_rereading"] == true => TrackStatus::Rereading,
            _ => TrackStatus::Reading,
        };
        let mut e = entry(
            status,
            list["num_chapters_read"].as_f64().unwrap_or(0.0),
            list["score"].as_f64().unwrap_or(0.0),
        );
        e.title = str_of(&v["title"]);
        e.total_chapters = v["num_chapters"].as_u64().unwrap_or(0) as u32;
        e.url = Some(format!("https://myanimelist.net/manga/{id}"));
        Ok(Some(e))
    }
    async fn push(
        &self,
        s: &Session,
        id: &str,
        existing: Option<&RemoteEntry>,
        u: &EntryUpdate,
    ) -> Result<RemoteEntry> {
        let body = form(&[
            ("status", Self::status_to(u.status)),
            ("num_chapters_read", &(u.progress as i64).to_string()),
            ("score", &(u.score.round() as i64).to_string()),
            (
                "is_rereading",
                if u.status == TrackStatus::Rereading {
                    "true"
                } else {
                    "false"
                },
            ),
        ]);
        let mut headers = bearer(s);
        headers.push(("Content-Type", "application/x-www-form-urlencoded".into()));
        send(
            &self.http,
            "PUT",
            &format!("{}/v2/manga/{id}/my_list_status", self.api),
            &headers,
            Some(body),
        )
        .await?;
        let mut e = written(existing, u, None);
        e.score = u.score.round();
        Ok(e)
    }
}

// ----------------------------------------------------------------------------- AniList

pub struct AniList {
    http: Arc<HttpClient>,
    site: String,
    api: String,
}

impl AniList {
    pub fn new(http: Arc<HttpClient>, ep: &Endpoints) -> Self {
        Self {
            http,
            site: ep.anilist_site.clone(),
            api: ep.anilist_api.clone(),
        }
    }

    async fn gql(&self, token: &str, query: &str, vars: Value) -> Result<Value> {
        let reply = send_raw(
            &self.http,
            "POST",
            &self.api,
            &[
                ("Authorization", format!("Bearer {token}")),
                ("Content-Type", "application/json".into()),
            ],
            Some(json!({ "query": query, "variables": vars }).to_string()),
        )
        .await?;
        let v = reply.json().unwrap_or(Value::Null);
        if let Some(errors) = v["errors"].as_array().filter(|e| !e.is_empty()) {
            let msg = str_of(&errors[0]["message"]);
            let status = errors[0]["status"].as_i64().unwrap_or(reply.status as i64);
            return Err(if status == 401 || status == 403 || msg.contains("Invalid token") {
                VelvetError::Auth(msg)
            } else if status == 404 {
                VelvetError::NotFound(msg)
            } else {
                VelvetError::Network(format!("AniList: {msg}"))
            });
        }
        util::check(reply)?;
        Ok(v["data"].clone())
    }

    fn status_to(s: TrackStatus) -> &'static str {
        match s {
            TrackStatus::Reading => "CURRENT",
            TrackStatus::Completed => "COMPLETED",
            TrackStatus::OnHold => "PAUSED",
            TrackStatus::Dropped => "DROPPED",
            TrackStatus::PlanToRead => "PLANNING",
            TrackStatus::Rereading => "REPEATING",
        }
    }

    fn status_from(s: &str) -> TrackStatus {
        match s {
            "COMPLETED" => TrackStatus::Completed,
            "PAUSED" => TrackStatus::OnHold,
            "DROPPED" => TrackStatus::Dropped,
            "PLANNING" => TrackStatus::PlanToRead,
            "REPEATING" => TrackStatus::Rereading,
            _ => TrackStatus::Reading,
        }
    }

    fn title_of(m: &Value) -> String {
        opt_str(&m["title"]["english"])
            .or_else(|| opt_str(&m["title"]["romaji"]))
            .or_else(|| opt_str(&m["title"]["native"]))
            .unwrap_or_default()
    }
}

const ANILIST_MEDIA: &str =
    "id chapters status siteUrl title { romaji english native } coverImage { large } description(asHtml: false)";

#[async_trait]
impl Tracker for AniList {
    fn id(&self) -> &'static str {
        "anilist"
    }
    fn name(&self) -> &'static str {
        "AniList"
    }
    fn auth_kind(&self) -> TrackerAuthKind {
        TrackerAuthKind::OAuthImplicit
    }
    /// Without a registered application the user creates one on anilist.co (Settings → Developer) while signed in.
    fn provision_url(&self) -> Option<String> {
        Some(format!("{}/login", self.site))
    }
    fn authorize_url(&self, cfg: &ClientConfig, _redirect: &str, state: &str, _verifier: &str) -> Result<String> {
        // The redirect URL is the one registered for the client; AniList does not accept the parameter.
        authorize(
            &format!("{}/api/v2/oauth/authorize", self.site),
            &[
                ("client_id", &cfg.client_id),
                ("response_type", "token"),
                ("state", state),
            ],
        )
    }
    async fn login(&self, _cfg: &ClientConfig, input: &LoginInput) -> Result<Session> {
        let token = input
            .token
            .clone()
            .ok_or_else(|| VelvetError::Auth("the callback carries no access token".into()))?;
        let data = self.gql(&token, "query { Viewer { id name } }", json!({})).await?;
        Ok(Session {
            access_token: token,
            refresh_token: None,
            expires_at: input.expires_in.map(|s| now_s() + s).unwrap_or(0),
            user_id: str_of(&data["Viewer"]["id"]),
            username: str_of(&data["Viewer"]["name"]),
        })
    }
    async fn search(&self, s: &Session, query: &str) -> Result<Vec<TrackSearchResult>> {
        let q = format!(
            "query ($q: String) {{ Page(perPage: 25) {{ media(search: $q, type: MANGA) {{ {ANILIST_MEDIA} }} }} }}"
        );
        let data = self.gql(&s.access_token, &q, json!({ "q": query })).await?;
        Ok(data["Page"]["media"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|m| TrackSearchResult {
                        remote_id: str_of(&m["id"]),
                        title: Self::title_of(m),
                        cover_url: opt_str(&m["coverImage"]["large"]),
                        summary: opt_str(&m["description"]).map(|d| plain_text(&d)),
                        total_chapters: m["chapters"].as_u64().unwrap_or(0) as u32,
                        publishing_status: opt_str(&m["status"]),
                        url: opt_str(&m["siteUrl"]),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
    async fn fetch(&self, s: &Session, id: &str) -> Result<Option<RemoteEntry>> {
        let id: i64 = id
            .parse()
            .map_err(|_| VelvetError::Parse("invalid AniList id".into()))?;
        let q = "query ($id: Int) { Media(id: $id, type: MANGA) { id chapters siteUrl title { romaji english native }
                 mediaListEntry { id status progress score(format: POINT_100) } } }";
        let data = match self.gql(&s.access_token, q, json!({ "id": id })).await {
            Ok(d) => d,
            Err(VelvetError::NotFound(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        let media = &data["Media"];
        let list = &media["mediaListEntry"];
        if list.is_null() {
            return Ok(None);
        }
        let mut e = entry(
            Self::status_from(list["status"].as_str().unwrap_or("CURRENT")),
            list["progress"].as_f64().unwrap_or(0.0),
            score10(list["score"].as_f64().unwrap_or(0.0), 100.0),
        );
        e.entry_id = Some(str_of(&list["id"]));
        e.title = Self::title_of(media);
        e.total_chapters = media["chapters"].as_u64().unwrap_or(0) as u32;
        e.url = opt_str(&media["siteUrl"]);
        Ok(Some(e))
    }
    async fn push(
        &self,
        s: &Session,
        id: &str,
        existing: Option<&RemoteEntry>,
        u: &EntryUpdate,
    ) -> Result<RemoteEntry> {
        let id: i64 = id
            .parse()
            .map_err(|_| VelvetError::Parse("invalid AniList id".into()))?;
        let q = "mutation ($id: Int, $status: MediaListStatus, $progress: Int, $score: Int) {
                   SaveMediaListEntry(mediaId: $id, status: $status, progress: $progress, scoreRaw: $score) { id } }";
        let data = self
            .gql(
                &s.access_token,
                q,
                json!({ "id": id, "status": Self::status_to(u.status), "progress": u.progress as i64,
                        "score": (u.score * 10.0).round() as i64 }),
            )
            .await?;
        Ok(written(existing, u, opt_str(&data["SaveMediaListEntry"]["id"])))
    }
}

// -------------------------------------------------------------------------------- Kitsu

pub struct Kitsu {
    http: Arc<HttpClient>,
    base: String,
}

impl Kitsu {
    pub fn new(http: Arc<HttpClient>, ep: &Endpoints) -> Self {
        Self {
            http,
            base: ep.kitsu.clone(),
        }
    }

    fn headers(s: &Session) -> Vec<(&'static str, String)> {
        vec![
            ("Authorization", format!("Bearer {}", s.access_token)),
            ("Accept", "application/vnd.api+json".into()),
            ("Content-Type", "application/vnd.api+json".into()),
        ]
    }

    fn status_to(s: TrackStatus) -> &'static str {
        match s {
            TrackStatus::Reading | TrackStatus::Rereading => "current",
            TrackStatus::Completed => "completed",
            TrackStatus::OnHold => "on_hold",
            TrackStatus::Dropped => "dropped",
            TrackStatus::PlanToRead => "planned",
        }
    }

    fn manga_result(m: &Value) -> TrackSearchResult {
        let a = &m["attributes"];
        TrackSearchResult {
            remote_id: str_of(&m["id"]),
            title: opt_str(&a["canonicalTitle"]).unwrap_or_default(),
            cover_url: opt_str(&a["posterImage"]["small"]),
            summary: opt_str(&a["synopsis"]),
            total_chapters: a["chapterCount"].as_u64().unwrap_or(0) as u32,
            publishing_status: opt_str(&a["status"]),
            url: Some(format!("https://kitsu.io/manga/{}", str_of(&m["id"]))),
        }
    }
}

#[async_trait]
impl Tracker for Kitsu {
    fn id(&self) -> &'static str {
        "kitsu"
    }
    fn name(&self) -> &'static str {
        "Kitsu"
    }
    fn auth_kind(&self) -> TrackerAuthKind {
        TrackerAuthKind::WebSession
    }
    fn needs_client_id(&self) -> bool {
        false
    }
    /// Kitsu's OAuth server only knows the password grant, so the app signs in on kitsu.app itself and takes
    /// over the OAuth session the website obtained.
    fn web_login_url(&self) -> Option<String> {
        Some("https://kitsu.app/".into())
    }
    /// The public client published in the Kitsu API documentation.
    fn default_client(&self) -> Option<ClientConfig> {
        Some(ClientConfig {
            client_id: "dd031b32d2f56c990b1425efe6c42ad847e7fe3ab46bf1299f05ecd856bdb7dd".into(),
            client_secret: "54d7307928f63414defd96399fc31ba847961ceaecef3a5fd93144e960c0e151".into(),
            ..Default::default()
        })
    }
    async fn login(&self, cfg: &ClientConfig, input: &LoginInput) -> Result<Session> {
        let mut session = if let Some(token) = input.token.clone() {
            // Session of the kitsu.app website: the token is verified by the profile request below.
            Session {
                access_token: token,
                refresh_token: input.refresh_token.clone(),
                expires_at: input.expires_in.map(|s| now_s() + s).unwrap_or(0),
                ..Default::default()
            }
        } else {
            let (user, pass) = (
                input.username.clone().unwrap_or_default(),
                input.password.clone().unwrap_or_default(),
            );
            let v = token_request(
                &self.http,
                &format!("{}/oauth/token", self.base),
                &[
                    ("grant_type", "password"),
                    ("username", &user),
                    ("password", &pass),
                    ("client_id", &cfg.client_id),
                    ("client_secret", &cfg.client_secret),
                ],
            )
            .await?;
            oauth_session(&v)?
        };
        let me = send(
            &self.http,
            "GET",
            &format!("{}/edge/users?filter[self]=true", self.base),
            &Self::headers(&session),
            None,
        )
        .await?
        .json()?;
        let user = &me["data"][0];
        session.user_id = str_of(&user["id"]);
        session.username = opt_str(&user["attributes"]["name"]).unwrap_or(user_name(&session.user_id, &input.username));
        Ok(session)
    }
    async fn refresh(&self, cfg: &ClientConfig, s: &Session) -> Result<Session> {
        let rt = s
            .refresh_token
            .clone()
            .ok_or_else(|| VelvetError::Auth("no refresh token".into()))?;
        let url = format!("{}/oauth/token", self.base);
        // Tokens of the password grant were issued to Velvet's client, tokens taken over from the website to
        // the website's own (public) client: try the former, fall back to a plain refresh.
        let first = token_request(
            &self.http,
            &url,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &rt),
                ("client_id", &cfg.client_id),
                ("client_secret", &cfg.client_secret),
            ],
        )
        .await;
        let v = match first {
            Err(VelvetError::Auth(_)) => {
                token_request(
                    &self.http,
                    &url,
                    &[("grant_type", "refresh_token"), ("refresh_token", &rt)],
                )
                .await?
            }
            other => other?,
        };
        oauth_session(&v)
    }
    async fn search(&self, s: &Session, query: &str) -> Result<Vec<TrackSearchResult>> {
        let url = format!("{}/edge/manga?filter[text]={}&page[limit]=20", self.base, enc(query));
        let v = send(&self.http, "GET", &url, &Self::headers(s), None).await?.json()?;
        Ok(v["data"]
            .as_array()
            .map(|a| a.iter().map(Self::manga_result).collect())
            .unwrap_or_default())
    }
    async fn fetch(&self, s: &Session, id: &str) -> Result<Option<RemoteEntry>> {
        let url = format!(
            "{}/edge/library-entries?filter[user_id]={}&filter[manga_id]={}&include=manga&page[limit]=1",
            self.base,
            enc(&s.user_id),
            enc(id)
        );
        let v = send(&self.http, "GET", &url, &Self::headers(s), None).await?.json()?;
        let Some(item) = v["data"].as_array().and_then(|a| a.first()) else {
            return Ok(None);
        };
        let a = &item["attributes"];
        let status = match a["status"].as_str().unwrap_or("current") {
            "completed" => TrackStatus::Completed,
            "on_hold" => TrackStatus::OnHold,
            "dropped" => TrackStatus::Dropped,
            "planned" => TrackStatus::PlanToRead,
            _ if a["reconsuming"] == true => TrackStatus::Rereading,
            _ => TrackStatus::Reading,
        };
        let mut e = entry(
            status,
            a["progress"].as_f64().unwrap_or(0.0),
            score10(a["ratingTwenty"].as_f64().unwrap_or(0.0), 20.0),
        );
        e.entry_id = Some(str_of(&item["id"]));
        if let Some(m) = v["included"].as_array().and_then(|i| i.first()) {
            let r = Self::manga_result(m);
            e.title = r.title;
            e.total_chapters = r.total_chapters;
            e.url = r.url;
        }
        Ok(Some(e))
    }
    async fn push(
        &self,
        s: &Session,
        id: &str,
        existing: Option<&RemoteEntry>,
        u: &EntryUpdate,
    ) -> Result<RemoteEntry> {
        let rating = (u.score * 2.0).round() as i64;
        let attributes = json!({
            "status": Self::status_to(u.status),
            "progress": u.progress as i64,
            "reconsuming": u.status == TrackStatus::Rereading,
            "ratingTwenty": if rating >= 2 { json!(rating) } else { Value::Null },
        });
        let entry_id = existing.and_then(|e| e.entry_id.clone());
        let (method, url, body) = match &entry_id {
            Some(eid) => (
                "PATCH",
                format!("{}/edge/library-entries/{eid}", self.base),
                json!({ "data": { "id": eid, "type": "libraryEntries", "attributes": attributes } }),
            ),
            None => (
                "POST",
                format!("{}/edge/library-entries", self.base),
                json!({ "data": { "type": "libraryEntries", "attributes": attributes, "relationships": {
                        "user": { "data": { "type": "users", "id": s.user_id } },
                        "media": { "data": { "type": "manga", "id": id } } } } }),
            ),
        };
        let v = send(&self.http, method, &url, &Self::headers(s), Some(body.to_string()))
            .await?
            .json()?;
        Ok(written(existing, u, opt_str(&v["data"]["id"])))
    }
}

fn user_name(id: &str, typed: &Option<String>) -> String {
    typed
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| id.to_string())
}

// ------------------------------------------------------------------------ MangaUpdates

pub struct MangaUpdates {
    http: Arc<HttpClient>,
    base: String,
}

impl MangaUpdates {
    pub fn new(http: Arc<HttpClient>, ep: &Endpoints) -> Self {
        Self {
            http,
            base: ep.mangaupdates.clone(),
        }
    }

    /// MangaUpdates keeps titles in fixed lists.
    fn list_of(s: TrackStatus) -> i64 {
        match s {
            TrackStatus::Reading | TrackStatus::Rereading => 0,
            TrackStatus::PlanToRead => 1,
            TrackStatus::Completed => 2,
            TrackStatus::Dropped => 3,
            TrackStatus::OnHold => 4,
        }
    }

    fn status_of(list: i64) -> TrackStatus {
        match list {
            1 => TrackStatus::PlanToRead,
            2 => TrackStatus::Completed,
            3 => TrackStatus::Dropped,
            4 => TrackStatus::OnHold,
            _ => TrackStatus::Reading,
        }
    }

    fn series_id(id: &str) -> Result<u64> {
        id.parse()
            .map_err(|_| VelvetError::Parse("invalid MangaUpdates id".into()))
    }
}

#[async_trait]
impl Tracker for MangaUpdates {
    fn id(&self) -> &'static str {
        "mangaupdates"
    }
    fn name(&self) -> &'static str {
        "MangaUpdates"
    }
    fn auth_kind(&self) -> TrackerAuthKind {
        TrackerAuthKind::WebSession
    }
    fn needs_client_id(&self) -> bool {
        false
    }
    /// MangaUpdates has no OAuth. Its website signs members in with a session JWT (a cookie), which is the
    /// same token the API takes as `Authorization: Bearer`.
    fn web_login_url(&self) -> Option<String> {
        Some("https://www.mangaupdates.com/account/login".into())
    }
    async fn login(&self, _cfg: &ClientConfig, input: &LoginInput) -> Result<Session> {
        if let Some(token) = input.token.clone() {
            let session = Session {
                access_token: token,
                ..Default::default()
            };
            let reply = send_raw(
                &self.http,
                "GET",
                &format!("{}/v1/account/profile", self.base),
                &bearer(&session),
                None,
            )
            .await?;
            let v = match reply.status {
                200..=299 => reply.json()?,
                401 | 403 | 404 => return Err(VelvetError::Auth("the MangaUpdates session is not valid".into())),
                _ => {
                    util::check(reply)?;
                    Value::Null
                }
            };
            let user_id = opt_str(&v["user_id"]).or_else(|| opt_str(&v["context"]["user_id"]));
            let username = opt_str(&v["username"]).or_else(|| opt_str(&v["context"]["username"]));
            let user_id = user_id.ok_or_else(|| VelvetError::Auth("the MangaUpdates session is not valid".into()))?;
            return Ok(Session {
                username: username.unwrap_or_else(|| user_id.clone()),
                user_id,
                ..session
            });
        }
        let body = json!({ "username": input.username, "password": input.password });
        let reply = send_raw(
            &self.http,
            "PUT",
            &format!("{}/v1/account/login", self.base),
            &[("Content-Type", "application/json".into())],
            Some(body.to_string()),
        )
        .await?;
        let v = reply.json().unwrap_or(Value::Null);
        match reply.status {
            200..=299 => {}
            401 | 403 | 400 => {
                return Err(VelvetError::Auth(
                    opt_str(&v["reason"]).unwrap_or_else(|| "wrong username or password".into()),
                ))
            }
            _ => {
                util::check(reply)?;
            }
        }
        let ctx = &v["context"];
        Ok(Session {
            access_token: opt_str(&ctx["session_token"])
                .ok_or_else(|| VelvetError::Auth("login returned no session".into()))?,
            refresh_token: None,
            expires_at: 0,
            user_id: str_of(&ctx["uid"]),
            username: input.username.clone().unwrap_or_default(),
        })
    }
    async fn search(&self, s: &Session, query: &str) -> Result<Vec<TrackSearchResult>> {
        let body = json!({ "search": query, "perpage": 25 });
        let v = send(
            &self.http,
            "POST",
            &format!("{}/v1/series/search", self.base),
            &json_headers(bearer(s)),
            Some(body.to_string()),
        )
        .await?
        .json()?;
        Ok(v["results"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| {
                        let rec = &r["record"];
                        TrackSearchResult {
                            remote_id: str_of(&rec["series_id"]),
                            title: plain_text(&str_of(&rec["title"])),
                            cover_url: opt_str(&rec["image"]["url"]["original"]),
                            summary: opt_str(&rec["description"]).map(|d| plain_text(&d)),
                            total_chapters: 0,
                            publishing_status: opt_str(&rec["type"]),
                            url: opt_str(&rec["url"]),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
    async fn fetch(&self, s: &Session, id: &str) -> Result<Option<RemoteEntry>> {
        Self::series_id(id)?;
        let r = send(
            &self.http,
            "GET",
            &format!("{}/v1/lists/series/{id}", self.base),
            &bearer(s),
            None,
        )
        .await?;
        if r.status == 404 {
            return Ok(None);
        }
        let v = r.json()?;
        if v["list_id"].is_null() {
            return Ok(None);
        }
        let rating = send(
            &self.http,
            "GET",
            &format!("{}/v1/series/{id}/rating", self.base),
            &bearer(s),
            None,
        )
        .await?;
        let score = if rating.status == 404 {
            0.0
        } else {
            rating.json()?["rating"].as_f64().unwrap_or(0.0)
        };
        let mut e = entry(
            Self::status_of(v["list_id"].as_i64().unwrap_or(0)),
            v["status"]["chapter"].as_f64().unwrap_or(0.0),
            score.round(),
        );
        e.title = plain_text(&str_of(&v["series"]["title"]));
        e.entry_id = Some(id.to_string());
        Ok(Some(e))
    }
    async fn push(
        &self,
        s: &Session,
        id: &str,
        existing: Option<&RemoteEntry>,
        u: &EntryUpdate,
    ) -> Result<RemoteEntry> {
        let series = Self::series_id(id)?;
        let body = json!([{ "series": { "id": series }, "list_id": Self::list_of(u.status),
                            "status": { "chapter": u.progress as i64 } }]);
        let path = if existing.is_some() {
            "lists/series/update"
        } else {
            "lists/series"
        };
        send(
            &self.http,
            "POST",
            &format!("{}/v1/{path}", self.base),
            &json_headers(bearer(s)),
            Some(body.to_string()),
        )
        .await?;
        if u.score > 0.0 {
            send(
                &self.http,
                "PUT",
                &format!("{}/v1/series/{id}/rating", self.base),
                &json_headers(bearer(s)),
                Some(json!({ "rating": u.score }).to_string()),
            )
            .await?;
        }
        Ok(written(existing, u, Some(id.to_string())))
    }
}

// ---------------------------------------------------------------------------- Shikimori

pub struct Shikimori {
    http: Arc<HttpClient>,
    site: String,
}

impl Shikimori {
    pub fn new(http: Arc<HttpClient>, ep: &Endpoints) -> Self {
        Self {
            http,
            site: ep.shikimori.clone(),
        }
    }

    fn status_to(s: TrackStatus) -> &'static str {
        match s {
            TrackStatus::Reading => "watching",
            TrackStatus::Completed => "completed",
            TrackStatus::OnHold => "on_hold",
            TrackStatus::Dropped => "dropped",
            TrackStatus::PlanToRead => "planned",
            TrackStatus::Rereading => "rewatching",
        }
    }

    fn manga_result(&self, m: &Value) -> TrackSearchResult {
        let rel = |v: &Value| {
            opt_str(v).map(|p| {
                if p.starts_with("http") {
                    p
                } else {
                    format!("{}{p}", self.site)
                }
            })
        };
        TrackSearchResult {
            remote_id: str_of(&m["id"]),
            title: opt_str(&m["russian"])
                .or_else(|| opt_str(&m["name"]))
                .unwrap_or_default(),
            cover_url: rel(&m["image"]["original"]),
            summary: None,
            total_chapters: m["chapters"].as_u64().unwrap_or(0) as u32,
            publishing_status: opt_str(&m["status"]),
            url: rel(&m["url"]),
        }
    }
}

#[async_trait]
impl Tracker for Shikimori {
    fn id(&self) -> &'static str {
        "shikimori"
    }
    fn name(&self) -> &'static str {
        "Shikimori"
    }
    fn auth_kind(&self) -> TrackerAuthKind {
        TrackerAuthKind::OAuthCode
    }
    fn needs_client_secret(&self) -> bool {
        true
    }
    fn authorize_url(&self, cfg: &ClientConfig, redirect: &str, state: &str, _verifier: &str) -> Result<String> {
        authorize(
            &format!("{}/oauth/authorize", self.site),
            &[
                ("client_id", &cfg.client_id),
                ("redirect_uri", redirect),
                ("response_type", "code"),
                ("scope", "user_rates"),
                ("state", state),
            ],
        )
    }
    async fn login(&self, cfg: &ClientConfig, input: &LoginInput) -> Result<Session> {
        let code = input
            .code
            .clone()
            .ok_or_else(|| VelvetError::Auth("no authorization code".into()))?;
        let v = token_request_cfg(
            &self.http,
            cfg,
            "shikimori",
            &format!("{}/oauth/token", self.site),
            &[
                ("grant_type", "authorization_code"),
                ("client_id", &cfg.client_id),
                ("client_secret", &cfg.client_secret),
                ("code", &code),
                ("redirect_uri", &input.redirect_uri),
            ],
        )
        .await?;
        let mut session = oauth_session(&v)?;
        let me = send(
            &self.http,
            "GET",
            &format!("{}/api/users/whoami", self.site),
            &bearer(&session),
            None,
        )
        .await?
        .json()?;
        session.user_id = str_of(&me["id"]);
        session.username = str_of(&me["nickname"]);
        Ok(session)
    }
    async fn refresh(&self, cfg: &ClientConfig, s: &Session) -> Result<Session> {
        let rt = s
            .refresh_token
            .clone()
            .ok_or_else(|| VelvetError::Auth("no refresh token".into()))?;
        let v = token_request_cfg(
            &self.http,
            cfg,
            "shikimori",
            &format!("{}/oauth/token", self.site),
            &[
                ("grant_type", "refresh_token"),
                ("client_id", &cfg.client_id),
                ("client_secret", &cfg.client_secret),
                ("refresh_token", &rt),
            ],
        )
        .await?;
        oauth_session(&v)
    }
    async fn search(&self, s: &Session, query: &str) -> Result<Vec<TrackSearchResult>> {
        let url = format!("{}/api/mangas?search={}&limit=25", self.site, enc(query));
        let v = send(&self.http, "GET", &url, &bearer(s), None).await?.json()?;
        Ok(v.as_array()
            .map(|a| a.iter().map(|m| self.manga_result(m)).collect())
            .unwrap_or_default())
    }
    async fn fetch(&self, s: &Session, id: &str) -> Result<Option<RemoteEntry>> {
        let url = format!(
            "{}/api/v2/user_rates?user_id={}&target_id={}&target_type=Manga",
            self.site,
            enc(&s.user_id),
            enc(id)
        );
        let v = send(&self.http, "GET", &url, &bearer(s), None).await?.json()?;
        let Some(rate) = v.as_array().and_then(|a| a.first()) else {
            return Ok(None);
        };
        let status = match rate["status"].as_str().unwrap_or("watching") {
            "completed" => TrackStatus::Completed,
            "on_hold" => TrackStatus::OnHold,
            "dropped" => TrackStatus::Dropped,
            "planned" => TrackStatus::PlanToRead,
            "rewatching" => TrackStatus::Rereading,
            _ => TrackStatus::Reading,
        };
        let mut e = entry(
            status,
            rate["chapters"].as_f64().unwrap_or(0.0),
            rate["score"].as_f64().unwrap_or(0.0),
        );
        e.entry_id = Some(str_of(&rate["id"]));
        let details = send(
            &self.http,
            "GET",
            &format!("{}/api/mangas/{id}", self.site),
            &bearer(s),
            None,
        )
        .await?;
        if details.status != 404 {
            let r = self.manga_result(&details.json()?);
            e.title = r.title;
            e.total_chapters = r.total_chapters;
            e.url = r.url;
        }
        Ok(Some(e))
    }
    async fn push(
        &self,
        s: &Session,
        id: &str,
        existing: Option<&RemoteEntry>,
        u: &EntryUpdate,
    ) -> Result<RemoteEntry> {
        let rate = json!({ "user_id": s.user_id.parse::<i64>().unwrap_or(0), "target_id": id.parse::<i64>().unwrap_or(0),
                           "target_type": "Manga", "status": Self::status_to(u.status),
                           "chapters": u.progress as i64, "score": u.score.round() as i64 });
        let entry_id = existing.and_then(|e| e.entry_id.clone());
        let (method, url) = match &entry_id {
            Some(eid) => ("PATCH", format!("{}/api/v2/user_rates/{eid}", self.site)),
            None => ("POST", format!("{}/api/v2/user_rates", self.site)),
        };
        let v = send(
            &self.http,
            method,
            &url,
            &json_headers(bearer(s)),
            Some(json!({ "user_rate": rate }).to_string()),
        )
        .await?
        .json()?;
        Ok(written(existing, u, opt_str(&v["id"])))
    }
}

// ----------------------------------------------------------------------------- Bangumi

pub struct Bangumi {
    http: Arc<HttpClient>,
    site: String,
    api: String,
}

impl Bangumi {
    pub fn new(http: Arc<HttpClient>, ep: &Endpoints) -> Self {
        Self {
            http,
            site: ep.bangumi_site.clone(),
            api: ep.bangumi_api.clone(),
        }
    }

    fn type_to(s: TrackStatus) -> i64 {
        match s {
            TrackStatus::PlanToRead => 1,
            TrackStatus::Completed => 2,
            TrackStatus::Reading | TrackStatus::Rereading => 3,
            TrackStatus::OnHold => 4,
            TrackStatus::Dropped => 5,
        }
    }

    fn type_from(t: i64) -> TrackStatus {
        match t {
            1 => TrackStatus::PlanToRead,
            2 => TrackStatus::Completed,
            4 => TrackStatus::OnHold,
            5 => TrackStatus::Dropped,
            _ => TrackStatus::Reading,
        }
    }

    fn subject_result(m: &Value) -> TrackSearchResult {
        let id = str_of(&m["id"]);
        TrackSearchResult {
            url: Some(format!("https://bgm.tv/subject/{id}")),
            remote_id: id,
            title: opt_str(&m["name_cn"])
                .or_else(|| opt_str(&m["name"]))
                .unwrap_or_default(),
            cover_url: opt_str(&m["images"]["large"]).or_else(|| opt_str(&m["image"])),
            summary: opt_str(&m["summary"]),
            total_chapters: m["eps"].as_u64().or_else(|| m["total_episodes"].as_u64()).unwrap_or(0) as u32,
            publishing_status: opt_str(&m["platform"]),
        }
    }
}

#[async_trait]
impl Tracker for Bangumi {
    fn id(&self) -> &'static str {
        "bangumi"
    }
    fn name(&self) -> &'static str {
        "Bangumi"
    }
    fn auth_kind(&self) -> TrackerAuthKind {
        TrackerAuthKind::OAuthCode
    }
    fn needs_client_secret(&self) -> bool {
        true
    }
    fn authorize_url(&self, cfg: &ClientConfig, redirect: &str, state: &str, _verifier: &str) -> Result<String> {
        authorize(
            &format!("{}/oauth/authorize", self.site),
            &[
                ("client_id", &cfg.client_id),
                ("response_type", "code"),
                ("redirect_uri", redirect),
                ("state", state),
            ],
        )
    }
    async fn login(&self, cfg: &ClientConfig, input: &LoginInput) -> Result<Session> {
        let code = input
            .code
            .clone()
            .ok_or_else(|| VelvetError::Auth("no authorization code".into()))?;
        let v = token_request_cfg(
            &self.http,
            cfg,
            "bangumi",
            &format!("{}/oauth/access_token", self.site),
            &[
                ("grant_type", "authorization_code"),
                ("client_id", &cfg.client_id),
                ("client_secret", &cfg.client_secret),
                ("code", &code),
                ("redirect_uri", &input.redirect_uri),
            ],
        )
        .await?;
        let mut session = oauth_session(&v)?;
        let me = send(
            &self.http,
            "GET",
            &format!("{}/v0/me", self.api),
            &bearer(&session),
            None,
        )
        .await?
        .json()?;
        session.user_id = opt_str(&me["id"])
            .or_else(|| opt_str(&v["user_id"]))
            .unwrap_or_default();
        session.username = opt_str(&me["nickname"])
            .or_else(|| opt_str(&me["username"]))
            .unwrap_or_default();
        Ok(session)
    }
    async fn refresh(&self, cfg: &ClientConfig, s: &Session) -> Result<Session> {
        let rt = s
            .refresh_token
            .clone()
            .ok_or_else(|| VelvetError::Auth("no refresh token".into()))?;
        let redirect = super::redirect_uri("bangumi");
        let v = token_request_cfg(
            &self.http,
            cfg,
            "bangumi",
            &format!("{}/oauth/access_token", self.site),
            &[
                ("grant_type", "refresh_token"),
                ("client_id", &cfg.client_id),
                ("client_secret", &cfg.client_secret),
                ("refresh_token", &rt),
                ("redirect_uri", &redirect),
            ],
        )
        .await?;
        oauth_session(&v)
    }
    async fn search(&self, s: &Session, query: &str) -> Result<Vec<TrackSearchResult>> {
        let body = json!({ "keyword": query, "filter": { "type": [1] } });
        let v = send(
            &self.http,
            "POST",
            &format!("{}/v0/search/subjects?limit=25", self.api),
            &json_headers(bearer(s)),
            Some(body.to_string()),
        )
        .await?
        .json()?;
        Ok(v["data"]
            .as_array()
            .map(|a| a.iter().map(Self::subject_result).collect())
            .unwrap_or_default())
    }
    async fn fetch(&self, s: &Session, id: &str) -> Result<Option<RemoteEntry>> {
        let r = send(
            &self.http,
            "GET",
            &format!("{}/v0/users/-/collections/{id}", self.api),
            &bearer(s),
            None,
        )
        .await?;
        if r.status == 404 {
            return Ok(None);
        }
        let v = r.json()?;
        let mut e = entry(
            Self::type_from(v["type"].as_i64().unwrap_or(3)),
            v["ep_status"].as_f64().unwrap_or(0.0),
            v["rate"].as_f64().unwrap_or(0.0),
        );
        e.entry_id = Some(id.to_string());
        let subject = send(
            &self.http,
            "GET",
            &format!("{}/v0/subjects/{id}", self.api),
            &bearer(s),
            None,
        )
        .await?;
        if subject.status != 404 {
            let r = Self::subject_result(&subject.json()?);
            e.title = r.title;
            e.total_chapters = r.total_chapters;
            e.url = r.url;
        }
        Ok(Some(e))
    }
    async fn push(
        &self,
        s: &Session,
        id: &str,
        existing: Option<&RemoteEntry>,
        u: &EntryUpdate,
    ) -> Result<RemoteEntry> {
        let body =
            json!({ "type": Self::type_to(u.status), "rate": u.score.round() as i64, "ep_status": u.progress as i64 });
        let method = if existing.is_some() { "PATCH" } else { "POST" };
        send(
            &self.http,
            method,
            &format!("{}/v0/users/-/collections/{id}", self.api),
            &json_headers(bearer(s)),
            Some(body.to_string()),
        )
        .await?;
        Ok(written(existing, u, Some(id.to_string())))
    }
}

// -------------------------------------------------------------------------------- Hikka

pub struct Hikka {
    http: Arc<HttpClient>,
    site: String,
    api: String,
}

impl Hikka {
    pub fn new(http: Arc<HttpClient>, ep: &Endpoints) -> Self {
        Self {
            http,
            site: ep.hikka_site.clone(),
            api: ep.hikka_api.clone(),
        }
    }

    fn headers(s: &Session) -> Vec<(&'static str, String)> {
        vec![
            ("auth", s.access_token.clone()),
            ("Content-Type", "application/json".into()),
        ]
    }

    fn status_to(s: TrackStatus) -> &'static str {
        match s {
            TrackStatus::Reading | TrackStatus::Rereading => "reading",
            TrackStatus::Completed => "completed",
            TrackStatus::OnHold => "on_hold",
            TrackStatus::Dropped => "dropped",
            TrackStatus::PlanToRead => "planned",
        }
    }

    fn manga_result(&self, m: &Value) -> TrackSearchResult {
        let slug = str_of(&m["slug"]);
        TrackSearchResult {
            url: Some(format!("{}/manga/{slug}", self.site)),
            remote_id: slug,
            title: opt_str(&m["title_ua"])
                .or_else(|| opt_str(&m["title_en"]))
                .or_else(|| opt_str(&m["title_original"]))
                .unwrap_or_default(),
            cover_url: opt_str(&m["image"]),
            summary: None,
            total_chapters: m["chapters"].as_u64().unwrap_or(0) as u32,
            publishing_status: opt_str(&m["status"]),
        }
    }
}

#[async_trait]
impl Tracker for Hikka {
    fn id(&self) -> &'static str {
        "hikka"
    }
    fn name(&self) -> &'static str {
        "Hikka"
    }
    fn auth_kind(&self) -> TrackerAuthKind {
        TrackerAuthKind::Reference
    }
    fn needs_client_secret(&self) -> bool {
        true
    }
    fn web_login_url(&self) -> Option<String> {
        Some(format!("{}/login", self.site))
    }
    /// `client_id` is the client *reference* of the application registered on hikka.io.
    fn authorize_url(&self, cfg: &ClientConfig, _redirect: &str, _state: &str, _verifier: &str) -> Result<String> {
        authorize(
            &format!("{}/oauth", self.site),
            &[("reference", &cfg.client_id), ("scope", "readlist,read:user-details")],
        )
    }
    async fn login(&self, cfg: &ClientConfig, input: &LoginInput) -> Result<Session> {
        // Web sign-in: hikka.io keeps the user's own API token in its `auth` cookie.
        if let Some(token) = input.token.clone() {
            let mut session = Session {
                access_token: token,
                ..Default::default()
            };
            let r = send_raw(
                &self.http,
                "GET",
                &format!("{}/user/me", self.api),
                &Self::headers(&session),
                None,
            )
            .await?;
            if matches!(r.status, 400 | 401 | 403 | 404) {
                return Err(VelvetError::Auth("Hikka rejected the session".into()));
            }
            let me = util::check(r)?.json()?;
            session.user_id = str_of(&me["reference"]);
            session.username = str_of(&me["username"]);
            if session.user_id.is_empty() {
                return Err(VelvetError::Auth("Hikka returned no profile for the session".into()));
            }
            return Ok(session);
        }
        let reference = input
            .reference
            .clone()
            .ok_or_else(|| VelvetError::Auth("the callback carries no reference".into()))?;
        // With a token broker the client secret is added server-side and never ships in the app.
        let (url, body) = if cfg.token_proxy.is_empty() {
            (
                format!("{}/auth/token", self.api),
                json!({ "request_reference": reference, "client_secret": cfg.client_secret }),
            )
        } else {
            (
                format!("{}/hikka/token", cfg.token_proxy.trim_end_matches('/')),
                json!({ "request_reference": reference }),
            )
        };
        let reply = send_raw(
            &self.http,
            "POST",
            &url,
            &[("Content-Type", "application/json".into())],
            Some(body.to_string()),
        )
        .await?;
        if matches!(reply.status, 400 | 401 | 403 | 404) {
            return Err(VelvetError::Auth(format!(
                "sign-in rejected: {}",
                util::snippet(&reply.text)
            )));
        }
        let v = util::check(reply)?.json()?;
        let mut session = Session {
            access_token: opt_str(&v["secret"]).ok_or_else(|| VelvetError::Auth("no token in the response".into()))?,
            expires_at: v["expiration"].as_i64().unwrap_or(0),
            ..Default::default()
        };
        let me = send(
            &self.http,
            "GET",
            &format!("{}/user/me", self.api),
            &Self::headers(&session),
            None,
        )
        .await?
        .json()?;
        session.user_id = str_of(&me["reference"]);
        session.username = str_of(&me["username"]);
        Ok(session)
    }
    async fn search(&self, s: &Session, query: &str) -> Result<Vec<TrackSearchResult>> {
        let body = json!({ "media_type": [], "status": [], "only_translated": false, "magazines": [], "genres": [],
                           "score": [0, 10], "query": query, "sort": ["score:desc", "scored_by:desc"] });
        let v = send(
            &self.http,
            "POST",
            &format!("{}/manga?page=1&size=25", self.api),
            &Self::headers(s),
            Some(body.to_string()),
        )
        .await?
        .json()?;
        Ok(v["list"]
            .as_array()
            .map(|a| a.iter().map(|m| self.manga_result(m)).collect())
            .unwrap_or_default())
    }
    async fn fetch(&self, s: &Session, slug: &str) -> Result<Option<RemoteEntry>> {
        let r = send(
            &self.http,
            "GET",
            &format!("{}/read/manga/{slug}", self.api),
            &Self::headers(s),
            None,
        )
        .await?;
        if r.status == 404 {
            return Ok(None);
        }
        let v = r.json()?;
        let status = match v["status"].as_str().unwrap_or("reading") {
            "completed" => TrackStatus::Completed,
            "on_hold" => TrackStatus::OnHold,
            "dropped" => TrackStatus::Dropped,
            "planned" => TrackStatus::PlanToRead,
            _ if v["rereads"].as_i64().unwrap_or(0) > 0 && v["status"] == "reading" => TrackStatus::Rereading,
            _ => TrackStatus::Reading,
        };
        let mut e = entry(
            status,
            v["chapters"].as_f64().unwrap_or(0.0),
            v["score"].as_f64().unwrap_or(0.0),
        );
        e.entry_id = Some(slug.to_string());
        let content = if v["content"].is_object() {
            v["content"].clone()
        } else {
            let d = send(
                &self.http,
                "GET",
                &format!("{}/manga/{slug}", self.api),
                &Self::headers(s),
                None,
            )
            .await?;
            if d.status == 404 {
                Value::Null
            } else {
                d.json()?
            }
        };
        if content.is_object() {
            let r = self.manga_result(&content);
            e.title = r.title;
            e.total_chapters = r.total_chapters;
            e.url = r.url;
        }
        e.raw = Some(v);
        Ok(Some(e))
    }
    async fn push(
        &self,
        s: &Session,
        slug: &str,
        existing: Option<&RemoteEntry>,
        u: &EntryUpdate,
    ) -> Result<RemoteEntry> {
        let raw = existing.and_then(|e| e.raw.clone()).unwrap_or(Value::Null);
        let mut rereads = raw["rereads"].as_i64().unwrap_or(0);
        if u.status == TrackStatus::Rereading && rereads == 0 {
            rereads = 1;
        }
        let body = json!({
            "note": raw["note"].as_str().unwrap_or(""),
            "chapters": u.progress as i64,
            "volumes": raw["volumes"].as_i64().unwrap_or(0),
            "rereads": rereads,
            "score": u.score.round() as i64,
            "status": Self::status_to(u.status),
            "start_date": raw["start_date"].clone(),
            "end_date": raw["end_date"].clone(),
        });
        send(
            &self.http,
            "PUT",
            &format!("{}/read/manga/{slug}", self.api),
            &Self::headers(s),
            Some(body.to_string()),
        )
        .await?;
        Ok(written(existing, u, Some(slug.to_string())))
    }
}

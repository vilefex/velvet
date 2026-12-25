//! Tracking services (MangaBaka, MyAnimeList, AniList, Kitsu, MangaUpdates, Shikimori, Bangumi, Hikka).
//!
//! * [`Tracker`] is the per-service API client (search, read an entry, write an entry, sign in).
//! * [`TrackingManager`] owns accounts (several per service), keeps credentials in the
//!   [`Vault`](crate::secrets::Vault), refreshes tokens and merges local and remote progress.
//!
//! Credentials never touch SQLite: a session is a JSON blob in the secret store (iOS Keychain).

pub mod services;
mod store;
pub mod util;

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::error::{Result, VelvetError};
use crate::net::HttpClient;
use crate::secrets::Vault;
use crate::settings::Settings;
use util::{now_s, random_token};

/// URL scheme the app registers; OAuth redirects go to `velvet://auth/<service>`.
pub const CALLBACK_SCHEME: &str = "velvet";
/// Setting: `local` keeps local status / score on conflicts, anything else (default) the tracker's.
pub const CONFLICT_POLICY_KEY: &str = "tracking.conflict_policy";
/// Tokens that expire within this many seconds are renewed proactively (3 days).
const SESSION_RENEW_AHEAD_S: i64 = 3 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum, Serialize, Deserialize)]
pub enum TrackStatus {
    Reading,
    Completed,
    OnHold,
    Dropped,
    PlanToRead,
    Rereading,
}

impl TrackStatus {
    pub fn to_i64(self) -> i64 {
        match self {
            TrackStatus::Reading => 0,
            TrackStatus::Completed => 1,
            TrackStatus::OnHold => 2,
            TrackStatus::Dropped => 3,
            TrackStatus::PlanToRead => 4,
            TrackStatus::Rereading => 5,
        }
    }
    pub fn from_i64(v: i64) -> Self {
        match v {
            1 => TrackStatus::Completed,
            2 => TrackStatus::OnHold,
            3 => TrackStatus::Dropped,
            4 => TrackStatus::PlanToRead,
            5 => TrackStatus::Rereading,
            _ => TrackStatus::Reading,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TrackerAuthKind {
    /// Browser sign-in returning an authorization `code` (PKCE where the service supports it).
    OAuthCode,
    /// Browser sign-in returning the token in the URL fragment.
    OAuthImplicit,
    /// Username + password exchanged for a token by the app.
    Password,
    /// Browser sign-in returning a one-time `reference` (Hikka).
    Reference,
    /// The service has no OAuth sign-in for apps (Kitsu, MangaUpdates): the user signs in on the real
    /// website inside the app and the API session of that website is verified and taken over
    /// ([`TrackingManager::complete_web_session`]).
    WebSession,
}

/// OAuth application credentials of the app on a service.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClientConfig {
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    /// Base URL of Velvet's token broker. Set for services whose token endpoint needs a client
    /// secret: the broker holds the secret, so the app (and the user) never see one.
    #[serde(default)]
    pub token_proxy: String,
}

#[derive(Debug, Clone, Default)]
pub struct LoginInput {
    pub code: Option<String>,
    pub token: Option<String>,
    pub expires_in: Option<i64>,
    pub reference: Option<String>,
    pub verifier: String,
    pub redirect_uri: String,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Refresh token that came with a web session (`token` is its access token).
    pub refresh_token: Option<String>,
}

/// What is kept in the secret store for an account.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Unix seconds, `0` = does not expire.
    #[serde(default)]
    pub expires_at: i64,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub username: String,
}

/// A user's list entry on a tracker.
#[derive(Debug, Clone)]
pub struct RemoteEntry {
    pub entry_id: Option<String>,
    pub status: TrackStatus,
    pub progress: f64,
    /// 0 (unset) … 10.
    pub score: f64,
    pub total_chapters: u32,
    pub title: String,
    pub url: Option<String>,
    /// Service specific data that must survive an update (Hikka keeps notes and dates there).
    pub raw: Option<serde_json::Value>,
}

/// Desired state to write.
#[derive(Debug, Clone)]
pub struct EntryUpdate {
    pub status: TrackStatus,
    pub progress: f64,
    pub score: f64,
}

#[async_trait]
pub trait Tracker: Send + Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn auth_kind(&self) -> TrackerAuthKind;
    fn needs_client_id(&self) -> bool {
        true
    }
    fn needs_client_secret(&self) -> bool {
        false
    }
    /// Pre-registered public client (documented by the service), used when the user configured none.
    fn default_client(&self) -> Option<ClientConfig> {
        None
    }
    /// The service's own sign-in page. Used by services with [`TrackerAuthKind::WebSession`] and, as a
    /// fallback, by OAuth services that can also take over the session of their website (Hikka, MangaBaka)
    /// when the build has no registered application for them.
    fn web_login_url(&self) -> Option<String> {
        None
    }
    /// Services whose website lets the signed-in user register an OAuth application of their own (AniList,
    /// MyAnimeList). When the build ships no application, the app signs in on this page, registers one for
    /// the user's account and stores its public client ID ([`TrackingManager::provision_client`]).
    fn provision_url(&self) -> Option<String> {
        None
    }
    fn authorize_url(&self, _cfg: &ClientConfig, _redirect: &str, _state: &str, _verifier: &str) -> Result<String> {
        Err(VelvetError::Auth(format!(
            "{} does not use browser sign-in",
            self.name()
        )))
    }
    async fn login(&self, cfg: &ClientConfig, input: &LoginInput) -> Result<Session>;
    async fn refresh(&self, _cfg: &ClientConfig, _session: &Session) -> Result<Session> {
        Err(VelvetError::Auth(format!(
            "{} session expired, sign in again",
            self.name()
        )))
    }
    async fn search(&self, session: &Session, query: &str) -> Result<Vec<TrackSearchResult>>;
    /// The user's entry for a title, `None` when it is not on the list.
    async fn fetch(&self, session: &Session, remote_id: &str) -> Result<Option<RemoteEntry>>;
    async fn push(
        &self,
        session: &Session,
        remote_id: &str,
        existing: Option<&RemoteEntry>,
        update: &EntryUpdate,
    ) -> Result<RemoteEntry>;
}

// ----------------------------------------------------------------------- FFI records

#[derive(Debug, Clone, uniffi::Record)]
pub struct TrackerAccount {
    pub id: i64,
    pub service: String,
    pub user_id: String,
    pub username: String,
    pub needs_reauth: bool,
    pub auto_sync: bool,
    pub created_at: i64,
    /// Why the account needs attention (expired / revoked session), shown next to "sign in again".
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TrackerInfo {
    pub id: String,
    pub name: String,
    pub auth: TrackerAuthKind,
    /// Sign-in can be started with this build (its application is registered, or the service
    /// needs none). The user never enters application credentials.
    pub available: bool,
    /// Why sign-in is unavailable (an unregistered application in a custom build).
    pub unavailable_reason: Option<String>,
    pub redirect_uri: String,
    pub accounts: Vec<TrackerAccount>,
    /// The build has no application for this service, but the user can create one on the service's own
    /// website (see [`Tracker::provision_url`]). Sign-in then starts at `provision_url`.
    pub needs_provisioning: bool,
    pub provision_url: Option<String>,
}

/// The public identifier of Velvet's own OAuth application on a service, supplied by the build.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TrackerApp {
    pub service: String,
    pub client_id: String,
}

#[derive(Default)]
struct AppRegistry {
    ids: HashMap<String, String>,
    broker: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AuthRequest {
    pub url: String,
    pub callback_scheme: String,
    pub state: String,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct TrackSearchResult {
    pub remote_id: String,
    pub title: String,
    pub cover_url: Option<String>,
    pub summary: Option<String>,
    pub total_chapters: u32,
    pub publishing_status: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TrackEntry {
    pub id: i64,
    pub manga_id: i64,
    pub account_id: i64,
    pub service: String,
    pub remote_id: String,
    pub title: String,
    pub remote_url: Option<String>,
    pub total_chapters: u32,
    pub status: TrackStatus,
    pub progress: f64,
    /// 0 = no score, otherwise 1…10.
    pub score: f64,
    pub last_synced: i64,
    /// Local changes that could not be sent yet (offline); retried automatically.
    pub dirty: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncReport {
    pub entry: TrackEntry,
    pub pushed: bool,
    /// Chapters marked as read locally because the tracker was ahead.
    pub pulled_chapters: u32,
    /// Fields (`status`, `score`) that were changed on both sides; resolved by the conflict policy.
    pub conflicts: Vec<String>,
}

/// Outcome of an edit applied to every tracker linked to a title.
#[derive(Debug, Clone, uniffi::Record)]
pub struct BulkSyncReport {
    pub reports: Vec<SyncReport>,
    /// `<service id>: <reason>` for every entry that could not be sent (it is retried later).
    pub failed: Vec<String>,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct AutoLinkSummary {
    pub linked: u32,
    pub unmatched: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct TrackUpdate {
    pub status: Option<TrackStatus>,
    pub score: Option<f64>,
    /// Raises local reading progress (chapters up to this number become read). Never lowers it.
    pub progress: Option<f64>,
}

/// Three-way merge of one field: `local` and `remote` against the value of the last sync.
/// Returns the merged value and whether both sides changed it differently.
fn merge3<T: Copy>(local: T, remote: T, base: T, eq: impl Fn(T, T) -> bool, prefer_local: bool) -> (T, bool) {
    match (!eq(local, base), !eq(remote, base)) {
        (false, false) => (local, false),
        (true, false) => (local, false),
        (false, true) => (remote, false),
        (true, true) if eq(local, remote) => (local, false),
        (true, true) => (if prefer_local { local } else { remote }, true),
    }
}

struct PendingAuth {
    state: String,
    verifier: String,
    redirect: String,
}

pub struct TrackingManager {
    db: Arc<Database>,
    vault: Arc<Vault>,
    settings: Arc<Settings>,
    trackers: HashMap<&'static str, Arc<dyn Tracker>>,
    pending: Mutex<HashMap<String, PendingAuth>>,
    apps: RwLock<AppRegistry>,
    refresh_lock: tokio::sync::Mutex<()>,
    /// Synchronisations run one at a time, so an older one cannot undo a newer edit.
    sync_lock: tokio::sync::Mutex<()>,
}

fn session_key(account_id: i64) -> String {
    format!("tracker.account.{account_id}")
}
fn client_key(service: &str) -> String {
    format!("tracker.client.{service}")
}
pub fn redirect_uri(service: &str) -> String {
    format!("{CALLBACK_SCHEME}://auth/{service}")
}

impl TrackingManager {
    pub fn new(db: Arc<Database>, vault: Arc<Vault>, settings: Arc<Settings>, http: Arc<HttpClient>) -> Self {
        Self::with_trackers(
            db,
            vault,
            settings,
            services::all(http, &services::Endpoints::production()),
        )
    }

    pub fn with_trackers(
        db: Arc<Database>,
        vault: Arc<Vault>,
        settings: Arc<Settings>,
        trackers: Vec<Arc<dyn Tracker>>,
    ) -> Self {
        Self {
            db,
            vault,
            settings,
            trackers: trackers.into_iter().map(|t| (t.id(), t)).collect(),
            pending: Mutex::new(HashMap::new()),
            apps: RwLock::new(AppRegistry::default()),
            refresh_lock: tokio::sync::Mutex::new(()),
            sync_lock: tokio::sync::Mutex::new(()),
        }
    }

    fn tracker(&self, service: &str) -> Result<Arc<dyn Tracker>> {
        self.trackers
            .get(service)
            .cloned()
            .ok_or_else(|| VelvetError::NotFound(format!("tracker `{service}`")))
    }

    // ------------------------------------------------------------- configuration

    /// Registers the applications Velvet is published with (public client IDs from the build) and
    /// the token broker for services that need a client secret.
    pub fn configure_apps(&self, apps: Vec<TrackerApp>, token_broker: &str) {
        let mut reg = self.apps.write().unwrap_or_else(|p| p.into_inner());
        reg.ids = apps
            .into_iter()
            .filter(|a| !a.client_id.trim().is_empty())
            .map(|a| (a.service, a.client_id.trim().to_string()))
            .collect();
        reg.broker = token_broker.trim().trim_end_matches('/').to_string();
    }

    /// The application used for a service: an explicit override ([`set_client`](Self::set_client),
    /// developer / test use), else the build's own application, else the service's public client.
    pub fn client(&self, service: &str) -> Result<ClientConfig> {
        let tracker = self.tracker(service)?;
        if let Some(raw) = self.vault.get(&client_key(service))? {
            if let Ok(cfg) = serde_json::from_str::<ClientConfig>(&raw) {
                if !cfg.client_id.is_empty() {
                    return Ok(cfg);
                }
            }
        }
        let mut cfg = tracker.default_client().unwrap_or_default();
        let reg = self.apps.read().unwrap_or_else(|p| p.into_inner());
        if let Some(id) = reg.ids.get(service) {
            cfg.client_id = id.clone();
        }
        if tracker.needs_client_secret() {
            cfg.token_proxy = reg.broker.clone();
        }
        Ok(cfg)
    }

    /// Developer / test override of the application of a service. The app itself never asks for it.
    pub fn set_client(&self, service: &str, client_id: &str, client_secret: &str) -> Result<()> {
        self.tracker(service)?;
        if client_id.trim().is_empty() {
            return self.vault.delete(&client_key(service));
        }
        let cfg = ClientConfig {
            client_id: client_id.trim().to_string(),
            client_secret: client_secret.trim().to_string(),
            token_proxy: String::new(),
        };
        self.vault.put(&client_key(service), &serde_json::to_string(&cfg)?)
    }

    /// `true` when the service is signed in on its website and the session of the site is taken over:
    /// always for [`TrackerAuthKind::WebSession`], and as a fallback for OAuth services that offer a web
    /// sign-in page while the build has no (complete) application for them.
    fn web_session_mode(&self, t: &Arc<dyn Tracker>, cfg: &ClientConfig) -> bool {
        t.auth_kind() == TrackerAuthKind::WebSession
            || (t.web_login_url().is_some() && self.oauth_missing(t, cfg).is_some())
    }

    /// `Some(reason)` when the OAuth application (client ID / token broker) is missing in this build.
    fn oauth_missing(&self, t: &Arc<dyn Tracker>, cfg: &ClientConfig) -> Option<String> {
        if t.needs_client_id() && cfg.client_id.is_empty() {
            return Some(format!(
                "This build of Velvet has no registered {} application (see docs/TRACKER_APPS.md).",
                t.name()
            ));
        }
        if t.needs_client_secret() && cfg.client_secret.is_empty() && cfg.token_proxy.is_empty() {
            return Some(format!(
                "{} needs Velvet's token broker, which is not configured in this build (see docs/TRACKER_APPS.md).",
                t.name()
            ));
        }
        None
    }

    /// The application has to be created on the service's website first.
    fn needs_provisioning(&self, t: &Arc<dyn Tracker>, cfg: &ClientConfig) -> bool {
        t.provision_url().is_some() && t.needs_client_id() && cfg.client_id.is_empty()
    }

    /// `None` when sign-in can start, otherwise why it cannot.
    fn unavailable(&self, t: &Arc<dyn Tracker>, cfg: &ClientConfig) -> Option<String> {
        if self.web_session_mode(t, cfg) || self.needs_provisioning(t, cfg) {
            return None;
        }
        self.oauth_missing(t, cfg)
    }

    pub fn services(&self) -> Result<Vec<TrackerInfo>> {
        let mut list = Vec::new();
        for t in self.trackers.values() {
            let cfg = self.client(t.id()).unwrap_or_default();
            let reason = self.unavailable(t, &cfg);
            let provisioning = self.needs_provisioning(t, &cfg);
            list.push(TrackerInfo {
                id: t.id().to_string(),
                name: t.name().to_string(),
                auth: if self.web_session_mode(t, &cfg) {
                    TrackerAuthKind::WebSession
                } else {
                    t.auth_kind()
                },
                available: reason.is_none(),
                unavailable_reason: reason,
                redirect_uri: redirect_uri(t.id()),
                accounts: self.db.accounts(Some(t.id()))?,
                needs_provisioning: provisioning,
                provision_url: if provisioning { t.provision_url() } else { None },
            });
        }
        list.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(list)
    }

    /// Stores the public client ID of the application that was created for the user on the service's website
    /// (AniList, MyAnimeList). Afterwards the regular OAuth sign-in works for that service.
    pub fn provision_client(&self, service: &str, client_id: &str) -> Result<()> {
        let t = self.tracker(service)?;
        if t.provision_url().is_none() {
            return Err(VelvetError::Auth(format!("{} needs no application", t.name())));
        }
        let id = client_id.trim();
        if id.is_empty() || id.len() > 128 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err(VelvetError::Auth("the service returned an unusable client ID".into()));
        }
        self.set_client(service, id, "")
    }

    // --------------------------------------------------------------- sign-in

    fn check_client(&self, t: &Arc<dyn Tracker>, cfg: &ClientConfig) -> Result<()> {
        match self.unavailable(t, cfg) {
            Some(reason) => Err(VelvetError::Auth(reason)),
            None => Ok(()),
        }
    }

    /// Starts a browser sign-in. Open `url` in the in-app web view. OAuth services redirect to
    /// `callback_scheme://...`: pass that URL to [`complete_auth`](Self::complete_auth). For
    /// [`TrackerAuthKind::WebSession`] services `url` is the website's own sign-in page, there is no
    /// callback (`callback_scheme` is empty) and the session is handed over with
    /// [`complete_web_session`](Self::complete_web_session).
    pub fn begin_auth(&self, service: &str) -> Result<AuthRequest> {
        let t = self.tracker(service)?;
        let cfg = self.client(service)?;
        if t.auth_kind() == TrackerAuthKind::Password {
            return Err(VelvetError::Auth(format!("{} uses a username and password", t.name())));
        }
        if self.web_session_mode(&t, &cfg) {
            let url = t
                .web_login_url()
                .ok_or_else(|| VelvetError::Auth(format!("{} has no sign-in page", t.name())))?;
            return Ok(AuthRequest {
                url,
                callback_scheme: String::new(),
                state: String::new(),
            });
        }
        if self.needs_provisioning(&t, &cfg) {
            return Err(VelvetError::Auth(format!(
                "There is no registered {} application yet: sign in on the website once so Velvet can create one for your account.",
                t.name()
            )));
        }
        self.check_client(&t, &cfg)?;
        let state = random_token(32);
        let verifier = random_token(64);
        let redirect = redirect_uri(service);
        let url = t.authorize_url(&cfg, &redirect, &state, &verifier)?;
        self.pending.lock().unwrap_or_else(|p| p.into_inner()).insert(
            service.to_string(),
            PendingAuth {
                state: state.clone(),
                verifier,
                redirect,
            },
        );
        Ok(AuthRequest {
            url,
            callback_scheme: CALLBACK_SCHEME.to_string(),
            state,
        })
    }

    pub async fn complete_auth(&self, service: &str, callback_url: &str) -> Result<TrackerAccount> {
        let t = self.tracker(service)?;
        // A callback is only accepted for a sign-in this app started (and only once).
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(service)
            .ok_or_else(|| VelvetError::Auth("no sign-in in progress for this service".into()))?;
        let params = util::callback_params(callback_url)?;
        if let Some(err) = params.get("error") {
            let detail = params.get("error_description").map(String::as_str).unwrap_or("");
            return Err(VelvetError::Auth(format!("{err} {detail}").trim().to_string()));
        }
        match params.get("state") {
            Some(s) if *s != pending.state => return Err(VelvetError::Auth("state mismatch, sign-in rejected".into())),
            None if t.auth_kind() == TrackerAuthKind::OAuthCode => {
                return Err(VelvetError::Auth(
                    "the callback carries no state, sign-in rejected".into(),
                ))
            }
            _ => {}
        }
        let input = LoginInput {
            code: params.get("code").cloned(),
            token: params.get("access_token").cloned(),
            expires_in: params.get("expires_in").and_then(|v| v.parse().ok()),
            reference: params.get("reference").cloned(),
            verifier: pending.verifier,
            redirect_uri: pending.redirect,
            ..Default::default()
        };
        let cfg = self.client(service)?;
        let session = t.login(&cfg, &input).await?;
        self.store_account(service, session)
    }

    /// Takes over the API session a service's own website created after the user signed in there
    /// (services with [`TrackerAuthKind::WebSession`]). The token is verified against the service's API
    /// before anything is stored; a rejected token is an [`VelvetError::Auth`].
    pub async fn complete_web_session(
        &self,
        service: &str,
        token: &str,
        refresh_token: Option<String>,
        expires_in: Option<i64>,
    ) -> Result<TrackerAccount> {
        let t = self.tracker(service)?;
        let cfg = self.client(service)?;
        if !self.web_session_mode(&t, &cfg) {
            return Err(VelvetError::Auth(format!("{} uses its OAuth sign-in page", t.name())));
        }
        let token = token.trim();
        if token.is_empty() {
            return Err(VelvetError::Auth("the website has not created a session yet".into()));
        }
        let input = LoginInput {
            token: Some(token.to_string()),
            refresh_token: refresh_token.filter(|r| !r.trim().is_empty()),
            expires_in: expires_in.filter(|s| *s > 0),
            ..Default::default()
        };
        let session = t.login(&cfg, &input).await?;
        self.store_account(service, session)
    }

    /// Direct username / password exchange for services whose API offers it (Kitsu, MangaUpdates).
    /// The app has no screen for it - sign-in goes through the website - this is for tests and tooling.
    pub async fn login_password(&self, service: &str, username: &str, password: &str) -> Result<TrackerAccount> {
        let t = self.tracker(service)?;
        if !matches!(t.auth_kind(), TrackerAuthKind::Password | TrackerAuthKind::WebSession) {
            return Err(VelvetError::Auth(format!("{} uses browser sign-in", t.name())));
        }
        let cfg = self.client(service)?;
        self.check_client(&t, &cfg)?;
        let input = LoginInput {
            username: Some(username.trim().to_string()),
            password: Some(password.to_string()),
            ..Default::default()
        };
        let session = t.login(&cfg, &input).await?;
        self.store_account(service, session)
    }

    fn store_account(&self, service: &str, session: Session) -> Result<TrackerAccount> {
        if session.access_token.is_empty() || session.user_id.is_empty() {
            return Err(VelvetError::Auth("the service returned no usable session".into()));
        }
        let id = self
            .db
            .upsert_account(service, &session.user_id, &session.username, now_s())?;
        // If the keychain write fails the account row must not look usable.
        if let Err(e) = self.vault.put(&session_key(id), &serde_json::to_string(&session)?) {
            let _ = self.db.delete_account(id);
            return Err(e);
        }
        self.db.account(id)
    }

    pub fn accounts(&self, service: Option<&str>) -> Result<Vec<TrackerAccount>> {
        self.db.accounts(service)
    }

    pub fn remove_account(&self, account_id: i64) -> Result<()> {
        self.db.account(account_id)?;
        self.vault.delete(&session_key(account_id))?;
        self.db.delete_account(account_id)
    }

    pub fn set_auto_sync(&self, account_id: i64, enabled: bool) -> Result<()> {
        self.db.set_account_auto_sync(account_id, enabled)
    }

    // ---------------------------------------------------------------- sessions

    fn load_session(&self, account_id: i64) -> Result<Session> {
        let raw = self
            .vault
            .get(&session_key(account_id))?
            .ok_or_else(|| VelvetError::Auth("credentials are missing, sign in again".into()))?;
        serde_json::from_str(&raw)
            .map_err(|_| VelvetError::Auth("stored credentials are damaged, sign in again".into()))
    }

    /// Marks an account as signed out (expired / revoked / missing credentials) with the reason.
    fn flag_reauth(&self, account_id: i64, reason: &str) {
        let _ = self.db.set_needs_reauth(account_id, true);
        let _ = self.db.set_account_error(account_id, Some(reason));
    }

    /// Renews tokens that are about to expire and flags accounts whose session is already dead,
    /// so the user hears about it before a sync fails. Returns how many tokens were renewed.
    pub async fn refresh_sessions(&self) -> u32 {
        let Ok(accounts) = self.db.accounts(None) else {
            return 0;
        };
        let mut renewed = 0;
        for acct in accounts.into_iter().filter(|a| !a.needs_reauth) {
            let session = match self.load_session(acct.id) {
                Ok(s) => s,
                Err(e) => {
                    self.flag_reauth(acct.id, &e.to_string());
                    continue;
                }
            };
            if session.expires_at == 0 || session.expires_at - now_s() > SESSION_RENEW_AHEAD_S {
                continue;
            }
            if session.refresh_token.is_none() && session.expires_at > now_s() {
                continue; // still valid and cannot be renewed: nothing to do yet
            }
            if self.live_session(&acct, true).await.is_ok() {
                renewed += 1;
            }
        }
        renewed
    }

    async fn live_session(&self, acct: &TrackerAccount, force: bool) -> Result<Session> {
        let mut session = self.load_session(acct.id)?;
        let expiring = session.expires_at > 0 && session.expires_at - now_s() < 60;
        if !force && !expiring {
            return Ok(session);
        }
        let _guard = self.refresh_lock.lock().await;
        // Someone else may have refreshed while we waited.
        let current = self.load_session(acct.id)?;
        let still_expiring = current.expires_at > 0 && current.expires_at - now_s() < 60;
        if current.access_token != session.access_token && !still_expiring {
            return Ok(current);
        }
        session = current;
        let tracker = self.tracker(&acct.service)?;
        let cfg = self.client(&acct.service)?;
        match tracker.refresh(&cfg, &session).await {
            Ok(mut fresh) => {
                if fresh.refresh_token.is_none() {
                    fresh.refresh_token = session.refresh_token.clone();
                }
                if fresh.user_id.is_empty() {
                    fresh.user_id = session.user_id.clone();
                    fresh.username = session.username.clone();
                }
                self.vault.put(&session_key(acct.id), &serde_json::to_string(&fresh)?)?;
                Ok(fresh)
            }
            Err(e) => {
                if matches!(e, VelvetError::Auth(_)) {
                    self.flag_reauth(acct.id, &e.to_string());
                }
                Err(e)
            }
        }
    }

    /// Runs `f` with a valid session; on a rejected token refreshes once and retries.
    async fn with_session<T, F, Fut>(&self, account_id: i64, f: F) -> Result<T>
    where
        F: Fn(Arc<dyn Tracker>, Session) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let acct = self.db.account(account_id)?;
        if acct.needs_reauth {
            return Err(VelvetError::Auth(format!("{} needs a new sign-in", acct.service)));
        }
        let tracker = self.tracker(&acct.service)?;
        let session = self.live_session(&acct, false).await?;
        match f(tracker.clone(), session).await {
            Err(VelvetError::Auth(_)) => {
                let session = self.live_session(&acct, true).await?;
                match f(tracker, session).await {
                    Err(VelvetError::Auth(m)) => {
                        self.flag_reauth(acct.id, &m);
                        Err(VelvetError::Auth(m))
                    }
                    other => other,
                }
            }
            other => other,
        }
    }

    // ------------------------------------------------------------ search / bind

    pub async fn search(&self, account_id: i64, query: &str) -> Result<Vec<TrackSearchResult>> {
        let q = query.trim().to_string();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        self.with_session(account_id, |t, s| {
            let q = q.clone();
            async move { t.search(&s, &q).await }
        })
        .await
    }

    /// Links a title to a tracker entry, imports the progress already on the tracker and
    /// synchronises both ways.
    pub async fn bind(&self, manga_id: i64, account_id: i64, found: TrackSearchResult) -> Result<SyncReport> {
        self.db.get_manga(manga_id)?;
        let rid = found.remote_id.clone();
        let remote = self
            .with_session(account_id, |t, s| {
                let rid = rid.clone();
                async move { t.fetch(&s, &rid).await }
            })
            .await?;
        let local = self.db.read_progress(manga_id)?;
        let (status, progress, score, snap, entry_id) = match &remote {
            Some(r) => (
                r.status,
                r.progress.max(local),
                r.score,
                Some((r.status, r.progress, r.score)),
                r.entry_id.clone(),
            ),
            None => (
                if local > 0.0 {
                    TrackStatus::Reading
                } else {
                    TrackStatus::PlanToRead
                },
                local,
                0.0,
                None,
                None,
            ),
        };
        let mut found = found;
        if let Some(r) = &remote {
            if found.total_chapters == 0 {
                found.total_chapters = r.total_chapters;
            }
            if found.title.is_empty() {
                found.title = r.title.clone();
            }
        }
        let id = self.db.upsert_entry(
            manga_id,
            account_id,
            &found,
            status,
            progress,
            score,
            snap,
            entry_id.as_deref(),
        )?;
        self.sync_entry(id, true).await
    }

    pub fn unbind(&self, entry_id: i64) -> Result<()> {
        self.db.delete_entry(entry_id)
    }

    pub fn entries(&self, manga_id: i64) -> Result<Vec<TrackEntry>> {
        self.db.entries_for_manga(manga_id)
    }

    /// Applies a user edit and sends it to the tracker.
    pub async fn update_entry(&self, entry_id: i64, update: TrackUpdate) -> Result<SyncReport> {
        let row = self.db.entry_row(entry_id)?;
        let status = update.status.unwrap_or(row.entry.status);
        let score = update.score.map(|s| s.clamp(0.0, 10.0)).unwrap_or(row.entry.score);
        self.db.set_entry_local(entry_id, status, score)?;
        if let Some(p) = update.progress {
            // Chapters are shared by all trackers of the title, so is the chosen progress.
            self.db.set_title_progress(row.entry.manga_id, p.max(0.0).floor())?;
        }
        let report = self.sync_entry(entry_id, true).await;
        if update.progress.is_some() {
            for id in self.db.auto_sync_entries(row.entry.manga_id)? {
                if id != entry_id {
                    let _ = self.sync_entry(id, true).await;
                }
            }
        }
        report
    }

    /// Applies one edit to every tracker linked to the title and sends it. An empty update just
    /// synchronises them all. One failing service does not stop the others.
    pub async fn update_all(&self, manga_id: i64, update: TrackUpdate) -> Result<BulkSyncReport> {
        let entries = self.db.entries_for_manga(manga_id)?;
        for entry in &entries {
            let status = update.status.unwrap_or(entry.status);
            let score = update.score.map(|s| s.clamp(0.0, 10.0)).unwrap_or(entry.score);
            self.db.set_entry_local(entry.id, status, score)?;
        }
        if let Some(p) = update.progress {
            self.db.set_title_progress(manga_id, p.max(0.0).floor())?;
        }
        let mut result = BulkSyncReport {
            reports: Vec::new(),
            failed: Vec::new(),
        };
        for entry in entries {
            match self.sync_entry(entry.id, true).await {
                Ok(report) => result.reports.push(report),
                Err(e) => result.failed.push(format!("{}: {e}", entry.service)),
            }
        }
        Ok(result)
    }

    // -------------------------------------------------------------------- sync

    /// Two-way synchronisation of one entry.
    ///
    /// * progress: the highest value wins - a tracker that is ahead marks local chapters as read,
    ///   local progress ahead is pushed; the tracker's progress is only lowered when the user
    ///   chose a lower one (marked chapters unread or picked the number of chapters read);
    /// * status / score: three-way merge against the snapshot of the last sync. A change on one side
    ///   only is applied to the other; a change on both sides is a conflict resolved by
    ///   `tracking.conflict_policy` and reported in [`SyncReport::conflicts`].
    ///
    /// `manual == false` (automatic updates after reading) behaves the same but never clears a
    /// remote score. Failures other than rejected credentials leave the entry `dirty` so that it
    /// is retried by [`sync_pending`](Self::sync_pending).
    pub async fn sync_entry(&self, entry_id: i64, manual: bool) -> Result<SyncReport> {
        let _guard = self.sync_lock.lock().await;
        let result = self.sync_inner(entry_id, manual).await;
        if let Err(e) = &result {
            if !matches!(e, VelvetError::NotFound(_)) {
                let _ = self.db.mark_entry_dirty(entry_id, &e.to_string());
            }
        }
        result
    }

    async fn sync_inner(&self, entry_id: i64, manual: bool) -> Result<SyncReport> {
        let (account_id, rid) = {
            let e = self.db.entry_row(entry_id)?.entry;
            (e.account_id, e.remote_id)
        };
        let remote = self
            .with_session(account_id, |t, s| {
                let rid = rid.clone();
                async move { t.fetch(&s, &rid).await }
            })
            .await?;

        // Read again: the user may have edited the entry while the tracker was answering.
        let row = self.db.entry_row(entry_id)?;
        let e = &row.entry;
        let forced = row.progress_override;

        let prefer_local = self.settings.get(CONFLICT_POLICY_KEY).as_deref() == Some("local");
        let mut conflicts = Vec::new();
        let mut pulled = 0u32;
        let mut progress = match forced {
            Some(p) => p,
            None => self.db.read_progress(e.manga_id)?,
        };
        let (mut status, mut score) = (e.status, e.score);

        if let Some(r) = &remote {
            if forced.is_none() && r.progress > progress {
                pulled = self.db.mark_read_up_to(e.manga_id, r.progress)?;
                progress = r.progress;
            }
            let (merged, conflict) = merge3(
                status,
                r.status,
                row.snap_status.unwrap_or(r.status),
                |a, b| a == b,
                prefer_local,
            );
            status = merged;
            if conflict {
                conflicts.push("status".to_string());
            }
            let (merged, conflict) = merge3(
                score,
                r.score,
                row.snap_score.unwrap_or(r.score),
                |a, b| (a - b).abs() <= 0.05,
                prefer_local,
            );
            score = merged;
            if conflict {
                conflicts.push("score".to_string());
            }
        }
        // Reading a title that was only planned starts it; reading it to the end completes it.
        if progress > 0.0 && matches!(status, TrackStatus::PlanToRead) {
            status = TrackStatus::Reading;
        }
        let total = remote
            .as_ref()
            .map(|r| r.total_chapters)
            .filter(|t| *t > 0)
            .unwrap_or(e.total_chapters);
        if total > 0 && progress >= f64::from(total) && status == TrackStatus::Reading {
            status = TrackStatus::Completed;
        }
        if !manual && remote.as_ref().is_some_and(|r| r.score > 0.0) && score == 0.0 {
            score = remote.as_ref().map(|r| r.score).unwrap_or(0.0);
        }

        let needs_push = match &remote {
            None => true,
            Some(r) => {
                r.progress < progress
                    || forced.is_some_and(|p| r.progress.floor() != p.floor())
                    || r.status != status
                    || (r.score - score).abs() > 0.05
            }
        };
        let update = EntryUpdate {
            status,
            progress,
            score,
        };
        let (final_remote, pushed) = if !needs_push {
            match remote.clone() {
                Some(r) => (r, false),
                None => return Err(VelvetError::Parse("tracker entry vanished during sync".into())),
            }
        } else {
            let rid = e.remote_id.clone();
            let existing = remote.clone();
            let written = self
                .with_session(account_id, |t, s| {
                    let (rid, existing, update) = (rid.clone(), existing.clone(), update.clone());
                    async move { t.push(&s, &rid, existing.as_ref(), &update).await }
                })
                .await?;
            (written, true)
        };
        self.db.save_sync(
            entry_id,
            final_remote.entry_id.as_deref(),
            &final_remote.title,
            final_remote.total_chapters,
            final_remote.status,
            forced.unwrap_or_else(|| final_remote.progress.max(progress)),
            final_remote.score,
            now_s(),
        )?;
        self.db.finish_progress_override(entry_id, forced)?;
        Ok(SyncReport {
            entry: self.db.entry_row(entry_id)?.entry,
            pushed,
            pulled_chapters: pulled,
            conflicts,
        })
    }

    /// Called after chapters were read: updates every automatically synchronised entry of the title.
    pub async fn on_chapters_read(&self, manga_id: i64) {
        let Ok(ids) = self.db.auto_sync_entries(manga_id) else {
            return;
        };
        for id in ids {
            let _ = self.sync_entry(id, false).await;
        }
    }

    /// Retries entries whose last update failed (offline, server error). Returns how many succeeded.
    pub async fn sync_pending(&self) -> u32 {
        let Ok(ids) = self.db.dirty_entries() else {
            return 0;
        };
        let mut ok = 0;
        for id in ids {
            if self.sync_entry(id, false).await.is_ok() {
                ok += 1;
            }
        }
        ok
    }

    /// Links every favourite that has no entry on the account yet to the search result whose
    /// title matches exactly (ignoring case and punctuation), importing the existing progress.
    pub async fn auto_link_library(&self, account_id: i64) -> Result<AutoLinkSummary> {
        let mut summary = AutoLinkSummary::default();
        for (manga_id, title) in self.db.favorites_without_entry(account_id)? {
            let results = match self.search(account_id, &title).await {
                Ok(r) => r,
                Err(VelvetError::Auth(m)) => return Err(VelvetError::Auth(m)),
                Err(VelvetError::Network(m)) if m.contains("429") => {
                    summary.failed += 1;
                    break;
                }
                Err(_) => {
                    summary.failed += 1;
                    continue;
                }
            };
            let wanted = util::normalize_title(&title);
            match results.into_iter().find(|r| util::normalize_title(&r.title) == wanted) {
                Some(found) => match self.bind(manga_id, account_id, found).await {
                    Ok(_) => summary.linked += 1,
                    Err(VelvetError::Auth(m)) => return Err(VelvetError::Auth(m)),
                    Err(_) => summary.failed += 1,
                },
                None => summary.unmatched += 1,
            }
        }
        Ok(summary)
    }
}

#[cfg(test)]
mod tests;

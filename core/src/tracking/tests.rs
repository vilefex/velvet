use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::services::{self, Endpoints};
use super::*;
use crate::models::{ChapterInfo, MangaInfo};
use crate::secrets::MemorySecretStore;
use crate::testutil::{serve, MockResponse, MockServer};

struct Fixture {
    mgr: TrackingManager,
    db: Arc<Database>,
    vault: Arc<Vault>,
    settings: Arc<Settings>,
    http: Arc<HttpClient>,
    ep: Endpoints,
}

fn fixture(server: &MockServer) -> Fixture {
    let db = Arc::new(Database::open_in_memory().unwrap());
    let vault = Arc::new(Vault::default());
    vault.attach(Arc::new(MemorySecretStore::default()));
    let settings = Arc::new(Settings::default());
    let http = Arc::new(HttpClient::new(Duration::ZERO).unwrap());
    let ep = Endpoints::under(&server.base);
    let mgr = TrackingManager::with_trackers(
        db.clone(),
        vault.clone(),
        settings.clone(),
        services::all(http.clone(), &ep),
    );
    Fixture {
        mgr,
        db,
        vault,
        settings,
        http,
        ep,
    }
}

/// A favourite title with chapters 1..=n (newest first, like a source list).
fn manga_with_chapters(db: &Database, n: u32) -> i64 {
    let id = db
        .upsert_manga(&MangaInfo {
            source_id: "s".into(),
            url: "/m".into(),
            title: "Berserk".into(),
            ..Default::default()
        })
        .unwrap();
    db.set_favorite(id, true, 1).unwrap();
    let chapters: Vec<ChapterInfo> = (1..=n)
        .rev()
        .map(|i| ChapterInfo {
            url: format!("/c/{i}"),
            name: format!("Chapter {i}"),
            number: i as f64,
            scanlator: None,
            date_upload: 0,
            alt: false,
        })
        .collect();
    db.sync_chapters(id, &chapters, 10).unwrap();
    id
}

fn read_chapter(db: &Database, manga: i64, number: f64) {
    let ch = db
        .chapters(manga)
        .unwrap()
        .into_iter()
        .find(|c| c.number == number)
        .unwrap();
    db.set_progress(ch.id, 0, true, 100).unwrap();
}

fn query_param(url: &str, key: &str) -> String {
    let parsed = url::Url::parse(url).unwrap();
    parsed
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

#[tokio::test]
async fn myanimelist_pkce_import_push_and_token_refresh() {
    let refreshed = Arc::new(AtomicBool::new(false));
    let flag = refreshed.clone();
    let server = serve(move |r| match (r.method.as_str(), r.path.split('?').next().unwrap()) {
        ("POST", "/mal/v1/oauth2/token") if r.body.contains("grant_type=authorization_code") => {
            assert!(r.body.contains("code_verifier="), "PKCE verifier must be sent");
            MockResponse::json(json!({"access_token": "tok1", "refresh_token": "ref1", "expires_in": 3600}))
        }
        ("POST", "/mal/v1/oauth2/token") => {
            assert!(r.body.contains("grant_type=refresh_token") && r.body.contains("refresh_token=ref1"));
            flag.store(true, Ordering::SeqCst);
            MockResponse::json(json!({"access_token": "tok2", "refresh_token": "ref2", "expires_in": 3600}))
        }
        ("GET", "/mal-api/v2/users/@me") => MockResponse::json(json!({"id": 5, "name": "neo"})),
        ("GET", "/mal-api/v2/manga/10") => MockResponse::json(json!({"id": 10, "title": "Berserk", "num_chapters": 0,
            "my_list_status": {"status": "reading", "num_chapters_read": 12, "score": 8, "is_rereading": false}})),
        ("GET", "/mal-api/v2/manga") => MockResponse::json(json!({"data": [{"node": {"id": 10, "title": "Berserk",
            "num_chapters": 0, "main_picture": {"medium": "https://x/c.jpg"}}}]})),
        ("PUT", "/mal-api/v2/manga/10/my_list_status") => MockResponse::json(json!({})),
        _ => MockResponse::status(500, "unexpected"),
    })
    .await;
    let fx = fixture(&server);
    let manga = manga_with_chapters(&fx.db, 20);

    // Without an app client ID sign-in is refused with an explanation.
    assert!(
        matches!(fx.mgr.begin_auth("myanimelist"), Err(VelvetError::Auth(m)) if m.contains("registered MyAnimeList application"))
    );
    fx.mgr.set_client("myanimelist", "cid", "").unwrap();

    let req = fx.mgr.begin_auth("myanimelist").unwrap();
    assert_eq!(query_param(&req.url, "code_challenge_method"), "plain");
    assert_eq!(query_param(&req.url, "client_id"), "cid");
    assert_eq!(query_param(&req.url, "redirect_uri"), "velvet://auth/myanimelist");
    assert_eq!(query_param(&req.url, "state"), req.state);

    // A forged callback (wrong state) is rejected, and the pending sign-in is consumed.
    let forged = fx
        .mgr
        .complete_auth("myanimelist", "velvet://auth/myanimelist?code=evil&state=nope")
        .await;
    assert!(matches!(forged, Err(VelvetError::Auth(m)) if m.contains("state")));
    let replay = fx
        .mgr
        .complete_auth(
            "myanimelist",
            &format!("velvet://auth/myanimelist?code=c&state={}", req.state),
        )
        .await;
    assert!(replay.is_err(), "a consumed sign-in cannot be replayed");

    let req = fx.mgr.begin_auth("myanimelist").unwrap();
    let account = fx
        .mgr
        .complete_auth(
            "myanimelist",
            &format!("velvet://auth/myanimelist?code=abc&state={}", req.state),
        )
        .await
        .unwrap();
    assert_eq!((account.username.as_str(), account.user_id.as_str()), ("neo", "5"));
    // credentials live in the secret store only
    let stored = fx
        .vault
        .get(&format!("tracker.account.{}", account.id))
        .unwrap()
        .unwrap();
    assert!(stored.contains("tok1") && stored.contains("ref1"));

    let found = fx.mgr.search(account.id, "Berserk").await.unwrap();
    assert_eq!(found[0].remote_id, "10");

    // Binding imports the progress that already exists on the tracker (12 of 20 chapters).
    let report = fx.mgr.bind(manga, account.id, found[0].clone()).await.unwrap();
    assert_eq!(report.pulled_chapters, 12);
    assert!(!report.pushed);
    assert_eq!(report.entry.progress, 12.0);
    assert_eq!(report.entry.score, 8.0);
    assert_eq!(fx.db.read_progress(manga).unwrap(), 12.0);

    // Reading on locally pushes the new progress automatically.
    read_chapter(&fx.db, manga, 15.0);
    fx.mgr.on_chapters_read(manga).await;
    let put = server.seen().into_iter().rev().find(|r| r.method == "PUT").unwrap();
    assert!(
        put.body.contains("num_chapters_read=15") && put.body.contains("status=reading"),
        "{}",
        put.body
    );
    assert_eq!(put.headers["authorization"], "Bearer tok1");

    // An expiring token is refreshed transparently and the refresh token is kept.
    let mut session: Session = serde_json::from_str(
        &fx.vault
            .get(&format!("tracker.account.{}", account.id))
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    session.expires_at = util::now_s() - 5;
    fx.vault
        .put(
            &format!("tracker.account.{}", account.id),
            &serde_json::to_string(&session).unwrap(),
        )
        .unwrap();
    read_chapter(&fx.db, manga, 16.0);
    fx.mgr.on_chapters_read(manga).await;
    assert!(refreshed.load(Ordering::SeqCst));
    let put = server.seen().into_iter().rev().find(|r| r.method == "PUT").unwrap();
    assert_eq!(put.headers["authorization"], "Bearer tok2");
    assert!(put.body.contains("num_chapters_read=16"));
}

#[tokio::test]
async fn anilist_implicit_login_and_conflict_resolution() {
    let remote_status = Arc::new(Mutex::new("CURRENT".to_string()));
    let rs = remote_status.clone();
    let server = serve(move |r| {
        let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
        let q = v["query"].as_str().unwrap_or("");
        assert_eq!(r.headers.get("authorization").map(String::as_str), Some("Bearer T0K"));
        if q.contains("Viewer") {
            MockResponse::json(json!({"data": {"Viewer": {"id": 77, "name": "ani"}}}))
        } else if q.contains("SaveMediaListEntry") {
            *rs.lock().unwrap() = v["variables"]["status"].as_str().unwrap().to_string();
            MockResponse::json(json!({"data": {"SaveMediaListEntry": {"id": 900}}}))
        } else if q.contains("mediaListEntry") {
            let status = rs.lock().unwrap().clone();
            MockResponse::json(
                json!({"data": {"Media": {"id": 30013, "chapters": 0, "siteUrl": "https://anilist.co/manga/30013",
                "title": {"romaji": "Berserk", "english": null},
                "mediaListEntry": {"id": 900, "status": status, "progress": 3, "score": 80}}}}),
            )
        } else {
            MockResponse::json(json!({"data": {"Page": {"media": []}}}))
        }
    })
    .await;
    let fx = fixture(&server);
    fx.mgr.set_client("anilist", "77", "").unwrap();
    let manga = manga_with_chapters(&fx.db, 10);

    let req = fx.mgr.begin_auth("anilist").unwrap();
    assert!(req.url.contains("response_type=token"));
    let account = fx
        .mgr
        .complete_auth(
            "anilist",
            "velvet://auth/anilist#access_token=T0K&token_type=Bearer&expires_in=31536000",
        )
        .await
        .unwrap();
    assert_eq!(account.username, "ani");
    // a callback without a pending sign-in is ignored
    assert!(fx
        .mgr
        .complete_auth("anilist", "velvet://auth/anilist#access_token=evil")
        .await
        .is_err());

    let found = TrackSearchResult {
        remote_id: "30013".into(),
        title: "Berserk".into(),
        ..Default::default()
    };
    let report = fx.mgr.bind(manga, account.id, found).await.unwrap();
    assert_eq!(
        (report.entry.progress, report.entry.score, report.entry.status),
        (3.0, 8.0, TrackStatus::Reading)
    );
    assert_eq!(report.pulled_chapters, 3);

    // Local edit: "Completed". Meanwhile the tracker changed to "Paused": a real conflict.
    fx.db
        .set_entry_local(report.entry.id, TrackStatus::Completed, 8.0)
        .unwrap();
    *remote_status.lock().unwrap() = "PAUSED".into();
    let r = fx.mgr.sync_entry(report.entry.id, true).await.unwrap();
    assert_eq!(r.conflicts, vec!["status".to_string()]);
    assert_eq!(r.entry.status, TrackStatus::OnHold, "default policy: the tracker wins");
    assert!(!r.pushed);

    // With the "local" policy the same conflict is resolved the other way and pushed.
    fx.settings.set(CONFLICT_POLICY_KEY, Some("local"));
    fx.db
        .set_entry_local(report.entry.id, TrackStatus::Completed, 8.0)
        .unwrap();
    *remote_status.lock().unwrap() = "DROPPED".into();
    let r = fx.mgr.sync_entry(report.entry.id, true).await.unwrap();
    assert_eq!(r.conflicts, vec!["status".to_string()]);
    assert_eq!(r.entry.status, TrackStatus::Completed);
    assert!(r.pushed);
    assert_eq!(*remote_status.lock().unwrap(), "COMPLETED");

    // A change on one side only is not a conflict.
    fx.db
        .set_entry_local(report.entry.id, TrackStatus::OnHold, 8.0)
        .unwrap();
    let r = fx.mgr.sync_entry(report.entry.id, true).await.unwrap();
    assert!(r.conflicts.is_empty() && r.pushed);
    assert_eq!(*remote_status.lock().unwrap(), "PAUSED");
}

#[tokio::test]
async fn rejected_credentials_require_reauth_and_failures_are_retried() {
    let healthy = Arc::new(AtomicBool::new(false));
    let h = healthy.clone();
    let reject = Arc::new(AtomicBool::new(false));
    let rj = reject.clone();
    let server = serve(move |r| {
        let path = r.path.split('?').next().unwrap().to_string();
        match (r.method.as_str(), path.as_str()) {
            ("POST", "/kitsu/oauth/token") if r.body.contains("grant_type=password") => {
                assert!(r.body.contains("username=me%40x.org"), "{}", r.body);
                MockResponse::json(json!({"access_token": "k1", "refresh_token": "kr", "expires_in": 3600}))
            }
            ("POST", "/kitsu/oauth/token") => MockResponse::status(400, r#"{"error":"invalid_grant"}"#),
            ("GET", "/kitsu/edge/users") => {
                MockResponse::json(json!({"data": [{"id": "42", "attributes": {"name": "kit"}}]}))
            }
            _ if rj.load(Ordering::SeqCst) => MockResponse::status(401, r#"{"errors":[{"title":"Unauthorized"}]}"#),
            ("GET", "/kitsu/edge/library-entries") => MockResponse::json(json!({"data": [], "included": []})),
            ("POST", "/kitsu/edge/library-entries") if h.load(Ordering::SeqCst) => {
                assert!(
                    r.body.contains("\"progress\":2") && r.body.contains("\"manga\""),
                    "{}",
                    r.body
                );
                assert_eq!(r.headers["content-type"], "application/vnd.api+json");
                MockResponse::json(json!({"data": {"id": "555", "attributes": {}}}))
            }
            ("POST", "/kitsu/edge/library-entries") => MockResponse::status(503, "maintenance"),
            _ => MockResponse::status(500, "unexpected"),
        }
    })
    .await;
    let fx = fixture(&server);
    let manga = manga_with_chapters(&fx.db, 5);
    // wrong credentials → typed Auth error, nothing stored
    let account = fx.mgr.login_password("kitsu", "me@x.org", "pw").await.unwrap();
    assert_eq!(account.username, "kit");
    let found = TrackSearchResult {
        remote_id: "1".into(),
        title: "Berserk".into(),
        ..Default::default()
    };
    read_chapter(&fx.db, manga, 1.0);
    read_chapter(&fx.db, manga, 2.0);
    let entry_id = fx
        .db
        .upsert_entry(manga, account.id, &found, TrackStatus::Reading, 2.0, 0.0, None, None)
        .unwrap();

    // The tracker is down: the update fails but is remembered.
    assert!(fx.mgr.sync_entry(entry_id, false).await.is_err());
    assert!(fx.db.entry_row(entry_id).unwrap().entry.dirty);
    // It comes back: pending updates are delivered.
    healthy.store(true, Ordering::SeqCst);
    assert_eq!(fx.mgr.sync_pending().await, 1);
    let row = fx.db.entry_row(entry_id).unwrap();
    assert!(!row.entry.dirty && row.remote_entry_id.as_deref() == Some("555"));

    // The token is rejected and the refresh token is dead → the account needs a new sign-in.
    reject.store(true, Ordering::SeqCst);
    let err = fx.mgr.sync_entry(entry_id, false).await.unwrap_err();
    assert!(matches!(err, VelvetError::Auth(_)));
    assert!(fx.db.account(account.id).unwrap().needs_reauth);
    let again = fx.mgr.search(account.id, "x").await.unwrap_err();
    assert!(matches!(again, VelvetError::Auth(m) if m.contains("sign-in")));
    // Removing the account wipes its credentials.
    fx.mgr.remove_account(account.id).unwrap();
    assert!(fx
        .vault
        .get(&format!("tracker.account.{}", account.id))
        .unwrap()
        .is_none());
    assert!(fx.db.entries_for_manga(manga).unwrap().is_empty());
}

#[tokio::test]
async fn several_accounts_per_service() {
    let server = serve(|r| match r.path.split('?').next().unwrap() {
        "/mu/v1/account/login" => {
            let who = if r.body.contains("alice") {
                ("alice", 1)
            } else {
                ("bob", 2)
            };
            MockResponse::json(
                json!({"status": "success", "context": {"session_token": format!("s-{}", who.0), "uid": who.1}}),
            )
        }
        _ => MockResponse::status(500, "unexpected"),
    })
    .await;
    let fx = fixture(&server);
    let a = fx.mgr.login_password("mangaupdates", "alice", "x").await.unwrap();
    let b = fx.mgr.login_password("mangaupdates", "bob", "x").await.unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(fx.mgr.accounts(Some("mangaupdates")).unwrap().len(), 2);
    let info = fx.mgr.services().unwrap();
    assert_eq!(info.len(), 8);
    assert_eq!(info.iter().find(|i| i.id == "mangaupdates").unwrap().accounts.len(), 2);
    // logging in again as alice updates the existing account instead of duplicating it
    let a2 = fx.mgr.login_password("mangaupdates", "alice", "x").await.unwrap();
    assert_eq!(a2.id, a.id);
}

fn session() -> Session {
    Session {
        access_token: "T".into(),
        user_id: "9".into(),
        username: "u".into(),
        ..Default::default()
    }
}

fn update(status: TrackStatus, progress: f64, score: f64) -> EntryUpdate {
    EntryUpdate {
        status,
        progress,
        score,
    }
}

#[tokio::test]
async fn mangabaka_wire_format() {
    let server = serve(|r| {
        let path = r.path.split('?').next().unwrap();
        match (r.method.as_str(), path) {
            ("POST", "/mangabaka/auth/oauth2/token") => {
                assert!(r.body.contains("code_challenge_method=S256") && r.body.contains("code_verifier=ver"));
                MockResponse::json(json!({"access_token": "a", "refresh_token": "r", "expires_at": 4102444800i64}))
            }
            ("GET", "/mangabaka-api/v1/my/profile") => MockResponse::json(json!({"data": {"id": "u1", "nickname": "baka"}})),
            ("GET", "/mangabaka-api/v1/series/search") => MockResponse::json(json!({"data": [{"id": 5, "status": "completed",
                "total_chapters": "40", "titles": [{"language": "ja", "title": "ベルセルク"}, {"language": "en", "title": "Berserk", "is_primary": true}],
                "cover": {"x250": {"x1": "https://c/5.jpg"}}}]})),
            ("GET", "/mangabaka-api/v1/my/library/5") => MockResponse::json(json!({"data": {"id": 3, "state": "paused", "progress_chapter": 7, "rating": 85}})),
            ("GET", "/mangabaka-api/v1/my/library/6") => MockResponse::json(json!({"data": {"state": "reading"}})),
            ("GET", "/mangabaka-api/v1/series/5") => MockResponse::json(json!({"data": {"id": 5, "status": "completed", "total_chapters": "40",
                "titles": [{"language": "en", "title": "Berserk"}]}})),
            ("PUT", "/mangabaka-api/v1/my/library/5") | ("POST", "/mangabaka-api/v1/my/library/6") => {
                MockResponse::status(201, r#"{"status":201,"data":true}"#)
            }
            _ => MockResponse::status(500, "unexpected"),
        }
    })
    .await;
    let fx = fixture(&server);
    let t = services::MangaBaka::new(fx.http.clone(), &fx.ep);
    let cfg = ClientConfig {
        client_id: "c".into(),
        ..Default::default()
    };
    let url = t.authorize_url(&cfg, "velvet://auth/mangabaka", "st", "ver").unwrap();
    assert_eq!(query_param(&url, "code_challenge"), util::pkce_s256("ver"));
    let s = t
        .login(
            &cfg,
            &LoginInput {
                code: Some("code".into()),
                verifier: "ver".into(),
                redirect_uri: "velvet://auth/mangabaka".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (s.user_id.as_str(), s.username.as_str(), s.expires_at),
        ("u1", "baka", 4102444800)
    );
    let found = t.search(&s, "berserk").await.unwrap();
    assert_eq!((found[0].title.as_str(), found[0].total_chapters), ("Berserk", 40));
    let e = t.fetch(&s, "5").await.unwrap().unwrap();
    assert_eq!((e.status, e.progress, e.score), (TrackStatus::OnHold, 7.0, 8.5));
    assert!(
        t.fetch(&s, "6").await.unwrap().is_none(),
        "placeholder without id = not on the list"
    );
    t.push(&s, "5", Some(&e), &update(TrackStatus::Completed, 40.0, 9.0))
        .await
        .unwrap();
    t.push(&s, "6", None, &update(TrackStatus::Reading, 1.0, 0.0))
        .await
        .unwrap();
    let seen = server.seen();
    let put = seen.iter().find(|r| r.method == "PUT").unwrap();
    assert!(
        put.body.contains("\"rating\":90") && put.body.contains("\"state\":\"completed\""),
        "{}",
        put.body
    );
    assert_eq!(put.headers["authorization"], "Bearer a");
    let post = seen
        .iter()
        .find(|r| r.method == "POST" && r.path.contains("library"))
        .unwrap();
    assert!(post.body.contains("\"rating\":null"), "{}", post.body);
}

#[tokio::test]
async fn mangaupdates_shikimori_bangumi_hikka_wire_format() {
    let server = serve(|r| {
        let path = r.path.split('?').next().unwrap();
        match (r.method.as_str(), path) {
            // MangaUpdates
            ("GET", "/mu/v1/lists/series/123") => MockResponse::json(
                json!({"series": {"id": 123, "title": "Series"}, "list_id": 4, "status": {"chapter": 9}}),
            ),
            ("GET", "/mu/v1/series/123/rating") => MockResponse::json(json!({"rating": 7.4})),
            ("POST", "/mu/v1/lists/series/update") | ("PUT", "/mu/v1/series/123/rating") => {
                MockResponse::json(json!({"status": "success"}))
            }
            // Shikimori
            ("GET", "/shikimori/api/v2/user_rates") => {
                MockResponse::json(json!([{"id": 31, "score": 6, "status": "on_hold", "chapters": 4}]))
            }
            ("GET", "/shikimori/api/mangas/7") => MockResponse::json(
                json!({"id": 7, "name": "Berserk", "russian": "Берсерк", "chapters": 364, "url": "/mangas/7-berserk"}),
            ),
            ("PATCH", "/shikimori/api/v2/user_rates/31") => MockResponse::json(json!({"id": 31})),
            ("POST", "/shikimori/oauth/token") => {
                MockResponse::json(json!({"access_token": "s1", "refresh_token": "sr", "expires_in": 86400}))
            }
            ("GET", "/shikimori/api/users/whoami") => MockResponse::json(json!({"id": 3, "nickname": "shiki"})),
            // Bangumi
            ("GET", "/bangumi-api/v0/users/-/collections/8") => {
                MockResponse::json(json!({"type": 3, "rate": 9, "ep_status": 20, "vol_status": 2}))
            }
            ("GET", "/bangumi-api/v0/subjects/8") => {
                MockResponse::json(json!({"id": 8, "name": "ベルセルク", "name_cn": "烙印战士", "eps": 0}))
            }
            ("PATCH", "/bangumi-api/v0/users/-/collections/8") => MockResponse::status(204, ""),
            // Hikka
            ("POST", "/hikka-api/auth/token") => {
                MockResponse::json(json!({"secret": "hs", "expiration": 4102444800i64, "created": 1}))
            }
            ("GET", "/hikka-api/user/me") => {
                MockResponse::json(json!({"reference": "ref-1", "username": "hikka-user"}))
            }
            ("GET", "/hikka-api/read/manga/berserk") => MockResponse::json(
                json!({"reference": "x", "note": "keep me", "status": "reading", "chapters": 5,
                "volumes": 1, "rereads": 0, "score": 7, "start_date": 100, "end_date": null,
                "content": {"slug": "berserk", "title_en": "Berserk", "chapters": 364, "image": "https://i/b.jpg"}}),
            ),
            ("PUT", "/hikka-api/read/manga/berserk") => MockResponse::json(json!({})),
            _ => MockResponse::status(500, &format!("unexpected {path}")),
        }
    })
    .await;
    let fx = fixture(&server);
    let s = session();

    // MangaUpdates: status lives in a fixed list; rating is a separate resource
    let mu = services::MangaUpdates::new(fx.http.clone(), &fx.ep);
    let e = mu.fetch(&s, "123").await.unwrap().unwrap();
    assert_eq!((e.status, e.progress, e.score), (TrackStatus::OnHold, 9.0, 7.0));
    mu.push(&s, "123", Some(&e), &update(TrackStatus::Completed, 12.0, 8.0))
        .await
        .unwrap();

    // Shikimori: PATCH of the existing user rate
    let shiki = services::Shikimori::new(fx.http.clone(), &fx.ep);
    let cfg = ClientConfig {
        client_id: "c".into(),
        client_secret: "sec".into(),
        ..Default::default()
    };
    let ses = shiki
        .login(
            &cfg,
            &LoginInput {
                code: Some("x".into()),
                redirect_uri: "velvet://auth/shikimori".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!((ses.user_id.as_str(), ses.expires_at > util::now_s()), ("3", true));
    let e = shiki
        .fetch(
            &Session {
                user_id: "3".into(),
                ..s.clone()
            },
            "7",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (e.status, e.title.as_str(), e.total_chapters),
        (TrackStatus::OnHold, "Берсерк", 364)
    );
    shiki
        .push(&s, "7", Some(&e), &update(TrackStatus::Reading, 6.0, 7.0))
        .await
        .unwrap();

    // Bangumi: PATCH for existing, `ep_status` carries chapters
    let bgm = services::Bangumi::new(fx.http.clone(), &fx.ep);
    let e = bgm.fetch(&s, "8").await.unwrap().unwrap();
    assert_eq!((e.progress, e.score, e.title.as_str()), (20.0, 9.0, "烙印战士"));
    bgm.push(&s, "8", Some(&e), &update(TrackStatus::Completed, 25.0, 9.0))
        .await
        .unwrap();

    // Hikka: token exchange with the client secret, `auth` header, untouched note and dates
    let hikka = services::Hikka::new(fx.http.clone(), &fx.ep);
    let hs = hikka
        .login(
            &cfg,
            &LoginInput {
                reference: Some("rq".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!((hs.access_token.as_str(), hs.username.as_str()), ("hs", "hikka-user"));
    let e = hikka.fetch(&hs, "berserk").await.unwrap().unwrap();
    assert_eq!((e.progress, e.total_chapters, e.title.as_str()), (5.0, 364, "Berserk"));
    hikka
        .push(&hs, "berserk", Some(&e), &update(TrackStatus::Reading, 8.0, 7.0))
        .await
        .unwrap();

    let seen = server.seen();
    let find = |m: &str, p: &str| {
        seen.iter()
            .find(|r| r.method == m && r.path.starts_with(p))
            .unwrap_or_else(|| panic!("{m} {p}"))
            .clone()
    };
    let mu_post = find("POST", "/mu/v1/lists/series/update");
    assert!(
        mu_post.body.contains("\"list_id\":2") && mu_post.body.contains("\"chapter\":12"),
        "{}",
        mu_post.body
    );
    assert!(find("PUT", "/mu/v1/series/123/rating").body.contains("\"rating\":8"));
    let shiki_patch = find("PATCH", "/shikimori/api/v2/user_rates/31");
    assert!(
        shiki_patch.body.contains("\"status\":\"watching\"") && shiki_patch.body.contains("\"chapters\":6"),
        "{}",
        shiki_patch.body
    );
    assert!(shiki_patch.headers["user-agent"].starts_with("Velvet/"));
    let bgm_patch = find("PATCH", "/bangumi-api/v0/users/-/collections/8");
    assert!(
        bgm_patch.body.contains("\"type\":2") && bgm_patch.body.contains("\"ep_status\":25"),
        "{}",
        bgm_patch.body
    );
    let token = find("POST", "/hikka-api/auth/token");
    assert!(token.body.contains("request_reference") && token.body.contains("\"client_secret\":\"sec\""));
    let hikka_put = find("PUT", "/hikka-api/read/manga/berserk");
    assert_eq!(hikka_put.headers["auth"], "hs");
    assert!(
        hikka_put.body.contains("keep me")
            && hikka_put.body.contains("\"chapters\":8")
            && hikka_put.body.contains("\"start_date\":100"),
        "{}",
        hikka_put.body
    );
}

#[tokio::test]
async fn auto_link_matches_titles_exactly_and_imports() {
    let server = serve(|r| {
        let path = r.path.split('?').next().unwrap();
        match (r.method.as_str(), path) {
            ("GET", "/mal-api/v2/manga") => MockResponse::json(json!({"data": [
                {"node": {"id": 1, "title": "Berserk of Gluttony"}}, {"node": {"id": 2, "title": "berserk"}}]})),
            ("GET", "/mal-api/v2/manga/2") => MockResponse::json(json!({"id": 2, "title": "Berserk", "my_list_status": {"status": "reading", "num_chapters_read": 3, "score": 0}})),
            ("PUT", _) => MockResponse::json(json!({})),
            _ => MockResponse::status(500, "unexpected"),
        }
    })
    .await;
    let fx = fixture(&server);
    let manga = manga_with_chapters(&fx.db, 6);
    let other = fx
        .db
        .upsert_manga(&MangaInfo {
            source_id: "s".into(),
            url: "/other".into(),
            title: "Unknown title".into(),
            ..Default::default()
        })
        .unwrap();
    fx.db.set_favorite(other, true, 1).unwrap();
    let account = fx.db.upsert_account("myanimelist", "5", "neo", 1).unwrap();
    fx.vault
        .put(
            &format!("tracker.account.{account}"),
            &serde_json::to_string(&Session {
                access_token: "t".into(),
                user_id: "5".into(),
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();
    let summary = fx.mgr.auto_link_library(account).await.unwrap();
    assert_eq!((summary.linked, summary.unmatched, summary.failed), (1, 1, 0));
    assert_eq!(fx.db.entries_for_manga(manga).unwrap()[0].remote_id, "2");
    assert_eq!(fx.db.read_progress(manga).unwrap(), 3.0);
}

// ------------------------------------------------------------ zero-setup sign-in

fn app(service: &str, id: &str) -> TrackerApp {
    TrackerApp {
        service: service.into(),
        client_id: id.into(),
    }
}

#[tokio::test]
async fn services_are_available_when_the_build_registered_its_applications() {
    let server = serve(|_| MockResponse::status(500, "unused")).await;
    let fx = fixture(&server);
    let find = |fx: &Fixture, id: &str| fx.mgr.services().unwrap().into_iter().find(|s| s.id == id).unwrap();

    // a build without registered applications: only the services that need none can connect
    assert!(find(&fx, "kitsu").available);
    assert!(find(&fx, "mangaupdates").available);
    // MyAnimeList / AniList can still connect: the user's own application is created on the website first
    let mal = find(&fx, "myanimelist");
    assert!(mal.available && mal.needs_provisioning);
    assert!(mal.provision_url.unwrap().contains("apiconfig"));
    assert!(matches!(fx.mgr.begin_auth("myanimelist"), Err(VelvetError::Auth(_))));
    // Hikka / MangaBaka fall back to the session of their website
    for id in ["hikka", "mangabaka"] {
        let s = find(&fx, id);
        assert!(s.available && !s.needs_provisioning, "{id}");
        assert_eq!(s.auth, TrackerAuthKind::WebSession, "{id}");
    }

    // public client IDs from the build are enough for PKCE / implicit services; the user types nothing
    fx.mgr.configure_apps(
        vec![
            app("myanimelist", "mal-id"),
            app("anilist", "17"),
            app("mangabaka", "mb"),
        ],
        "",
    );
    assert!(find(&fx, "myanimelist").available);
    let req = fx.mgr.begin_auth("anilist").unwrap();
    assert_eq!(req.callback_scheme, "velvet");
    assert!(req.url.contains("client_id=17"), "{}", req.url);

    // services whose token endpoint needs a secret additionally need the broker
    assert!(!find(&fx, "shikimori").available);
    fx.mgr.configure_apps(
        vec![app("shikimori", "sh"), app("bangumi", "bg"), app("hikka", "hk")],
        "https://broker.example/",
    );
    for id in ["shikimori", "bangumi", "hikka"] {
        assert!(find(&fx, id).available, "{id}");
    }
    let cfg = fx.mgr.client("shikimori").unwrap();
    assert_eq!((cfg.client_id.as_str(), cfg.client_secret.as_str()), ("sh", ""));
    assert_eq!(cfg.token_proxy, "https://broker.example");
    // the broker is only used where a secret is required
    assert!(fx.mgr.client("myanimelist").unwrap().token_proxy.is_empty());
}

#[tokio::test]
async fn secret_services_exchange_codes_through_the_token_broker() {
    let server = serve(|r| {
        let path = r.path.split('?').next().unwrap();
        match (r.method.as_str(), path) {
            ("POST", "/broker/shikimori/token") => {
                assert!(
                    !r.body.contains("client_secret"),
                    "the app must not send a secret: {}",
                    r.body
                );
                assert!(
                    r.body.contains("client_id=sh") && r.body.contains("code=abc"),
                    "{}",
                    r.body
                );
                MockResponse::json(json!({"access_token": "s1", "refresh_token": "sr", "expires_in": 86400}))
            }
            ("POST", "/broker/bangumi/token") => {
                assert!(!r.body.contains("client_secret"), "{}", r.body);
                MockResponse::json(json!({"access_token": "b1", "refresh_token": "br", "expires_in": 86400}))
            }
            ("POST", "/broker/hikka/token") => {
                assert!(!r.body.contains("client_secret"), "{}", r.body);
                assert!(r.body.contains("request_reference"), "{}", r.body);
                MockResponse::json(json!({"secret": "hs", "expiration": 4102444800i64}))
            }
            ("GET", "/shikimori/api/users/whoami") => MockResponse::json(json!({"id": 3, "nickname": "shiki"})),
            ("GET", "/bangumi-api/v0/me") => MockResponse::json(json!({"id": 5, "nickname": "bgm"})),
            ("GET", "/hikka-api/user/me") => MockResponse::json(json!({"reference": "ref", "username": "hik"})),
            _ => MockResponse::status(500, "unexpected"),
        }
    })
    .await;
    let fx = fixture(&server);
    fx.mgr.configure_apps(
        vec![app("shikimori", "sh"), app("bangumi", "bg"), app("hikka", "hk")],
        &format!("{}/broker", server.base),
    );

    // Shikimori: begin → callback with the matching state → account stored
    let req = fx.mgr.begin_auth("shikimori").unwrap();
    let cb = format!("velvet://auth/shikimori?code=abc&state={}", req.state);
    let account = fx.mgr.complete_auth("shikimori", &cb).await.unwrap();
    assert_eq!((account.username.as_str(), account.needs_reauth), ("shiki", false));
    // a forged callback (wrong state) is rejected and a callback cannot be replayed
    assert!(fx.mgr.complete_auth("shikimori", &cb).await.is_err());
    let req = fx.mgr.begin_auth("shikimori").unwrap();
    let forged = "velvet://auth/shikimori?code=abc&state=evil".to_string();
    assert!(matches!(
        fx.mgr.complete_auth("shikimori", &forged).await,
        Err(VelvetError::Auth(_))
    ));
    drop(req);

    let req = fx.mgr.begin_auth("bangumi").unwrap();
    let cb = format!("velvet://auth/bangumi?code=zzz&state={}", req.state);
    assert_eq!(fx.mgr.complete_auth("bangumi", &cb).await.unwrap().username, "bgm");

    let req = fx.mgr.begin_auth("hikka").unwrap();
    let cb = format!("velvet://auth/hikka?reference=r1&state={}", req.state);
    assert_eq!(fx.mgr.complete_auth("hikka", &cb).await.unwrap().username, "hik");
    // the secret never reached the app or the keychain-backed vault
    assert!(fx.vault.get("tracker.client.shikimori").unwrap().is_none());
    assert_eq!(server.count("/broker/"), 3);
}

#[tokio::test]
async fn sessions_are_renewed_ahead_of_expiry_and_dead_ones_are_flagged() {
    let server = serve(|r| {
        let path = r.path.split('?').next().unwrap();
        match (r.method.as_str(), path) {
            ("POST", "/mal/v1/oauth2/token") if r.body.contains("refresh_token=good") => {
                MockResponse::json(json!({"access_token": "fresh", "refresh_token": "good2", "expires_in": 2_592_000}))
            }
            ("POST", "/mal/v1/oauth2/token") => MockResponse::status(400, r#"{"error":"invalid_grant"}"#),
            _ => MockResponse::status(500, "unexpected"),
        }
    })
    .await;
    let fx = fixture(&server);
    fx.mgr.set_client("myanimelist", "cid", "").unwrap();
    let put = |user: &str, refresh: &str, expires_at: i64| {
        let id = fx.db.upsert_account("myanimelist", user, user, 1).unwrap();
        let s = Session {
            access_token: "old".into(),
            refresh_token: Some(refresh.into()),
            expires_at,
            user_id: user.into(),
            username: user.into(),
        };
        fx.vault
            .put(&format!("tracker.account.{id}"), &serde_json::to_string(&s).unwrap())
            .unwrap();
        id
    };
    let soon = util::now_s() + 3600;
    let healthy = put("healthy", "good", soon);
    let revoked = put("revoked", "bad", soon);
    let far = put("far", "good", util::now_s() + 90 * 24 * 3600);

    assert_eq!(fx.mgr.refresh_sessions().await, 1);
    let accounts = fx.db.accounts(None).unwrap();
    let get = |id: i64| accounts.iter().find(|a| a.id == id).unwrap();
    assert!(!get(healthy).needs_reauth && get(healthy).last_error.is_none());
    assert!(get(revoked).needs_reauth);
    assert!(get(revoked).last_error.as_deref().unwrap_or("").contains("rejected"));
    assert!(!get(far).needs_reauth);
    assert_eq!(server.count("/mal/v1/oauth2/token"), 2); // the far-away token was left alone
    let renewed: Session =
        serde_json::from_str(&fx.vault.get(&format!("tracker.account.{healthy}")).unwrap().unwrap()).unwrap();
    assert_eq!(renewed.access_token, "fresh");

    // signing in again clears the flag and the reason
    fx.db.upsert_account("myanimelist", "revoked", "revoked", 2).unwrap();
    let again = fx.db.account(revoked).unwrap();
    assert!(!again.needs_reauth && again.last_error.is_none());
}

#[tokio::test]
async fn website_sessions_are_verified_before_they_are_taken_over() {
    let server = serve(|r| {
        let path = r.path.split('?').next().unwrap().to_string();
        let auth = r.headers.get("authorization").cloned().unwrap_or_default();
        match (r.method.as_str(), path.as_str()) {
            ("GET", "/kitsu/edge/users") if auth == "Bearer web-k" => {
                MockResponse::json(json!({"data": [{"id": "42", "attributes": {"name": "kit"}}]}))
            }
            ("GET", "/mu/v1/account/profile") if auth == "Bearer eyJ.web.mu" => {
                MockResponse::json(json!({"user_id": 7, "username": "mu-user"}))
            }
            ("GET", _) => MockResponse::status(401, r#"{"errors":[{"title":"Unauthorized"}]}"#),
            _ => MockResponse::status(500, "unexpected"),
        }
    })
    .await;
    let fx = fixture(&server);

    // The sign-in page is the service's own website, there is no callback to wait for.
    let kitsu = fx.mgr.begin_auth("kitsu").unwrap();
    assert_eq!(
        (kitsu.url.as_str(), kitsu.callback_scheme.as_str()),
        ("https://kitsu.app/", "")
    );
    let mu = fx.mgr.begin_auth("mangaupdates").unwrap();
    assert!(
        mu.url.starts_with("https://www.mangaupdates.com/account/login"),
        "{}",
        mu.url
    );
    assert!(fx
        .mgr
        .services()
        .unwrap()
        .iter()
        .all(|s| s.id != "kitsu" || s.auth == TrackerAuthKind::WebSession));

    // A token the service rejects is an Auth error and stores nothing.
    let err = fx
        .mgr
        .complete_web_session("kitsu", "stale", None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, VelvetError::Auth(_)));
    let err = fx
        .mgr
        .complete_web_session("mangaupdates", "stale", None, None)
        .await
        .unwrap_err();
    assert!(matches!(err, VelvetError::Auth(_)));
    assert!(fx.mgr.accounts(None).unwrap().is_empty());
    assert!(fx.mgr.complete_web_session("kitsu", " ", None, None).await.is_err());

    // Valid website sessions become accounts; the credentials land in the secret store only.
    let k = fx
        .mgr
        .complete_web_session("kitsu", "web-k", Some("web-r".into()), Some(3600))
        .await
        .unwrap();
    assert_eq!((k.user_id.as_str(), k.username.as_str()), ("42", "kit"));
    let stored: Session =
        serde_json::from_str(&fx.vault.get(&format!("tracker.account.{}", k.id)).unwrap().unwrap()).unwrap();
    assert_eq!(stored.refresh_token.as_deref(), Some("web-r"));
    assert!(stored.expires_at > util::now_s());
    let m = fx
        .mgr
        .complete_web_session("mangaupdates", "eyJ.web.mu", None, None)
        .await
        .unwrap();
    assert_eq!((m.user_id.as_str(), m.username.as_str()), ("7", "mu-user"));

    // OAuth services do not accept a website session.
    assert!(fx.mgr.complete_web_session("anilist", "x", None, None).await.is_err());
}

#[test]
fn shikimori_uses_its_current_domain() {
    // shikimori.one answers every request with a 301 to shikimori.io, which would drop POSTed token requests.
    assert_eq!(Endpoints::production().shikimori, "https://shikimori.io");
}

#[tokio::test]
async fn hikka_and_mangabaka_sign_in_with_the_website_session_when_the_build_has_no_application() {
    let server = serve(|r| {
        let path = r.path.split('?').next().unwrap().to_string();
        match (r.method.as_str(), path.as_str()) {
            ("GET", "/hikka-api/user/me") if r.headers.get("auth").map(String::as_str) == Some("hk-cookie") => {
                MockResponse::json(json!({"reference": "ref-9", "username": "hikka-web"}))
            }
            ("GET", "/mangabaka-api/v1/my/profile")
                if r.headers.get("x-api-key").map(String::as_str) == Some("mb-pat") =>
            {
                MockResponse::json(json!({"data": {"id": "u9", "nickname": "baka-web"}}))
            }
            ("GET", _) => MockResponse::status(401, "{}"),
            _ => MockResponse::status(500, "unexpected"),
        }
    })
    .await;
    let fx = fixture(&server);

    for (id, host) in [("hikka", "hikka"), ("mangabaka", "mangabaka")] {
        let req = fx.mgr.begin_auth(id).unwrap();
        assert!(req.url.ends_with("/login") && req.url.contains(host), "{}", req.url);
        assert_eq!(req.callback_scheme, "");
    }
    assert!(fx.mgr.complete_web_session("hikka", "wrong", None, None).await.is_err());
    assert!(fx
        .mgr
        .complete_web_session("mangabaka", "mb-wrong", None, None)
        .await
        .is_err());
    assert!(fx.mgr.accounts(None).unwrap().is_empty());

    let h = fx
        .mgr
        .complete_web_session("hikka", "hk-cookie", None, None)
        .await
        .unwrap();
    assert_eq!((h.user_id.as_str(), h.username.as_str()), ("ref-9", "hikka-web"));
    let m = fx
        .mgr
        .complete_web_session("mangabaka", "mb-pat", None, None)
        .await
        .unwrap();
    assert_eq!((m.user_id.as_str(), m.username.as_str()), ("u9", "baka-web"));

    // With the build's application the regular OAuth sign-in is used again.
    fx.mgr.configure_apps(vec![app("mangabaka", "mb")], "");
    let req = fx.mgr.begin_auth("mangabaka").unwrap();
    assert_eq!(req.callback_scheme, "velvet");
}

#[tokio::test]
async fn anilist_and_myanimelist_register_an_application_for_the_signed_in_user() {
    let server = serve(|_| MockResponse::status(500, "unused")).await;
    let fx = fixture(&server);
    let find = |fx: &Fixture, id: &str| fx.mgr.services().unwrap().into_iter().find(|s| s.id == id).unwrap();

    for id in ["anilist", "myanimelist"] {
        let s = find(&fx, id);
        assert!(s.available && s.needs_provisioning, "{id}");
        assert!(s.provision_url.is_some(), "{id}");
        assert!(matches!(fx.mgr.begin_auth(id), Err(VelvetError::Auth(m)) if m.contains("registered")));
    }
    assert!(fx.mgr.provision_client("anilist", "  ").is_err());
    assert!(fx.mgr.provision_client("anilist", "bad id&x").is_err());
    assert!(fx.mgr.provision_client("kitsu", "123").is_err());

    fx.mgr.provision_client("anilist", "31337").unwrap();
    fx.mgr
        .provision_client("myanimelist", "0123456789abcdef0123456789abcdef")
        .unwrap();
    for id in ["anilist", "myanimelist"] {
        let s = find(&fx, id);
        assert!(s.available && !s.needs_provisioning, "{id}");
        assert!(fx.mgr.begin_auth(id).unwrap().url.contains("client_id="), "{id}");
    }
}

#[tokio::test]
async fn chosen_progress_cascades_and_lowers_the_tracker() {
    // A MyAnimeList that remembers what was written to it.
    let state = Arc::new(Mutex::new((20i64, "completed".to_string(), 0i64)));
    let down = Arc::new(AtomicBool::new(false));
    let (remote, offline) = (state.clone(), down.clone());
    let server = serve(move |r| match (r.method.as_str(), r.path.split('?').next().unwrap()) {
        (_, _) if offline.load(Ordering::SeqCst) => MockResponse::status(500, "offline"),
        ("POST", "/mal/v1/oauth2/token") => {
            MockResponse::json(json!({"access_token": "tok", "refresh_token": "ref", "expires_in": 3600}))
        }
        ("GET", "/mal-api/v2/users/@me") => MockResponse::json(json!({"id": 5, "name": "neo"})),
        ("GET", "/mal-api/v2/manga/10") => {
            let s = remote.lock().unwrap();
            MockResponse::json(json!({"id": 10, "title": "Berserk", "num_chapters": 20,
                "my_list_status": {"status": s.1, "num_chapters_read": s.0, "score": s.2, "is_rereading": false}}))
        }
        ("PUT", "/mal-api/v2/manga/10/my_list_status") => {
            let mut s = remote.lock().unwrap();
            for (k, v) in url::form_urlencoded::parse(r.body.as_bytes()) {
                match k.as_ref() {
                    "num_chapters_read" => s.0 = v.parse().unwrap(),
                    "status" => s.1 = v.into_owned(),
                    "score" => s.2 = v.parse().unwrap(),
                    _ => {}
                }
            }
            MockResponse::json(json!({}))
        }
        _ => MockResponse::status(500, "unexpected"),
    })
    .await;
    let fx = fixture(&server);
    let manga = manga_with_chapters(&fx.db, 20);
    fx.mgr.set_client("myanimelist", "cid", "").unwrap();
    let req = fx.mgr.begin_auth("myanimelist").unwrap();
    let account = fx
        .mgr
        .complete_auth(
            "myanimelist",
            &format!("velvet://auth/myanimelist?code=abc&state={}", req.state),
        )
        .await
        .unwrap();
    let found = TrackSearchResult {
        remote_id: "10".into(),
        title: "Berserk".into(),
        ..Default::default()
    };
    fx.mgr.bind(manga, account.id, found).await.unwrap();

    let chapter = |n: f64| {
        fx.db
            .chapters(manga)
            .unwrap()
            .into_iter()
            .find(|c| c.number == n)
            .unwrap()
            .id
    };
    let read = || {
        let mut v: Vec<i64> = fx
            .db
            .chapters(manga)
            .unwrap()
            .into_iter()
            .filter(|c| c.read)
            .map(|c| c.number as i64)
            .collect();
        v.sort_unstable();
        v
    };
    assert_eq!(read(), (1..=20).collect::<Vec<_>>());

    // "15 is unread" clears 15..20 and the tracker follows down instead of restoring them.
    let changed = fx.db.mark_read_cascade(&[chapter(15.0)], false).unwrap();
    assert_eq!(changed, vec![manga]);
    fx.mgr.on_chapters_read(manga).await;
    assert_eq!(read(), (1..=14).collect::<Vec<_>>());
    assert_eq!(*state.lock().unwrap(), (14, "reading".to_string(), 0));

    // "17 is read" marks everything before it.
    fx.db.mark_read_cascade(&[chapter(17.0)], true).unwrap();
    fx.mgr.on_chapters_read(manga).await;
    assert_eq!(read(), (1..=17).collect::<Vec<_>>());
    assert_eq!(state.lock().unwrap().0, 17);

    // Status, score and chapters for all linked trackers at once.
    let report = fx
        .mgr
        .update_all(
            manga,
            TrackUpdate {
                status: Some(TrackStatus::OnHold),
                score: Some(9.0),
                progress: Some(5.0),
            },
        )
        .await
        .unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(read(), (1..=5).collect::<Vec<_>>());
    assert_eq!(*state.lock().unwrap(), (5, "on_hold".to_string(), 9));

    // Lowered while offline: the choice survives and is sent later.
    down.store(true, Ordering::SeqCst);
    fx.db.mark_read_cascade(&[chapter(3.0)], false).unwrap();
    fx.mgr.on_chapters_read(manga).await;
    assert!(fx.mgr.entries(manga).unwrap()[0].dirty);
    down.store(false, Ordering::SeqCst);
    let id = fx.mgr.entries(manga).unwrap()[0].id;
    fx.mgr.sync_entry(id, false).await.unwrap();
    assert_eq!(state.lock().unwrap().0, 2);
    assert_eq!(read(), vec![1, 2]);

    // Afterwards a tracker that is ahead is imported again, as before.
    state.lock().unwrap().0 = 8;
    fx.mgr.sync_entry(id, true).await.unwrap();
    assert_eq!(read(), (1..=8).collect::<Vec<_>>());
}

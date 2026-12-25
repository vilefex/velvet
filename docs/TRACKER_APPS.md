<sub>[← README](../README.md) · [Features](FEATURES.md) · [Sources](SOURCES.md) · [Extensions](EXTENSIONS.md) · [Architecture](ARCHITECTURE.md) · [Tracker apps](TRACKER_APPS.md)</sub>

# 🔑 Registering Velvet's tracker applications

Every service signs the user in on **its own website**, shown in Velvet's in-app web view (`WKWebView`, no external
browser, no Velvet-made form). OAuth services redirect to `velvet://auth/<service>` inside that web view; Kitsu and
MangaUpdates, which offer no OAuth sign-in for apps, are signed in on their real sites and Velvet takes over the API
session the site created (verified against the API before it is stored in the Keychain).

Users connect a tracker with one tap and never see client IDs. For that, the **project** (or whoever publishes a build)
registers one OAuth application per service once and builds the IDs into the app. This page is for maintainers.

* Redirect URI of every application: `velvet://auth/<service>` (`mangabaka`, `myanimelist`, `anilist`, `shikimori`,
  `bangumi`, `hikka`).
* Client **IDs** are public. Put them in `ios/Config/TrackerApps.local.xcconfig` (git-ignored) or into CI secrets; they
  end up in `Info.plist` (`VelvetTrackerApps`).
* Client **secrets** never go into the app. Shikimori, Bangumi and Hikka need one for the token exchange, so their
  secrets are configured on the [token broker](../server/token-broker/README.md); the app only knows its URL
  (`VELVET_TOKEN_BROKER_URL`).

> [!IMPORTANT]
> `ci.yml` currently passes the tracker secrets only to the **simulator** build. The `velvet.ipa` attached to a
> release is built by `scripts/package-ipa.sh` without them, so it behaves like a build without registered
> applications.

## Applications

| Service | Register at | Notes | Build setting |
|---|---|---|---|
| MangaBaka | MangaBaka developer settings | public client, PKCE S256 | `MANGABAKA_CLIENT_ID` |
| MyAnimeList | myanimelist.net → Profile → API | App Type **other** (public client, no secret), PKCE | `MAL_CLIENT_ID` |
| AniList | anilist.co → Settings → Developer | implicit grant (redirect URI as above) | `ANILIST_CLIENT_ID` |
| Shikimori | shikimori.io → OAuth applications | secret → broker `SHIKIMORI_CLIENT_SECRET` | `SHIKIMORI_CLIENT_ID` |
| Bangumi | bgm.tv → Developer → Applications | secret → broker `BANGUMI_CLIENT_SECRET` | `BANGUMI_CLIENT_ID` |
| Hikka | hikka.io → client settings | secret → broker `HIKKA_CLIENT_SECRET` | `HIKKA_CLIENT_REFERENCE` |
| Kitsu | – | no OAuth sign-in for apps: sign-in on kitsu.app in the in-app web view, the website's OAuth session is verified and taken over | – |
| MangaUpdates | – | no OAuth: sign-in on mangaupdates.com in the in-app web view, the site's session JWT (cookie) is verified against `/v1/account/profile` and used as `Bearer` | – |

## Builds without applications

The settings are empty in the repository, so a build made without them still works. Every service can be connected
without a registered application:

| Service | Without a registered application |
|---|---|
| Kitsu, MangaUpdates | web session (see above) |
| Hikka | sign in on hikka.io; the site's own API token (cookie `auth`) is verified against `/user/me` and taken over |
| MangaBaka | sign in on mangabaka.org; Velvet asks the site to create a personal access token (`mb-…`, the request the site's *Settings → API tokens* page sends) and uses it as `x-api-key` |
| AniList | sign in on anilist.co; Velvet registers a client *Velvet* (redirect `velvet://auth/anilist`) for that account through the site's developer API, then runs the normal implicit-grant sign-in |
| MyAnimeList | sign in on myanimelist.net; the *Create ID* form (Profile → API) is opened and pre-filled (App Type *other*, redirect `velvet://auth/myanimelist`), the user presses Submit, Velvet reads the client ID and runs the normal PKCE sign-in |
| Shikimori, Bangumi | need the registered application and the token broker (*Not available in this build* otherwise) |

When a build does ship an application (`MANGABAKA_CLIENT_ID`, `HIKKA_CLIENT_REFERENCE`, …) the regular OAuth sign-in is
used instead for that service.

## Notes

> [!TIP]
> For a URL in an `.xcconfig` write the scheme as `https:/$()/broker.example.com` (`//` starts a comment there).

Developer override (tests, experiments): `TrackingManager::set_client` stores a client for a service in the secret
store and takes precedence over the build's application; the app offers no UI for it.

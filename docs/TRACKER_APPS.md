# Registering Velvet's tracker applications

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

| Service | Register at | Notes | Build setting |
|---|---|---|---|
| MangaBaka | MangaBaka developer settings | public client, PKCE S256 | `MANGABAKA_CLIENT_ID` |
| MyAnimeList | myanimelist.net → Profile → API | App Type **other** (public client, no secret), PKCE | `MAL_CLIENT_ID` |
| AniList | anilist.co → Settings → Developer | implicit grant (redirect URI as above) | `ANILIST_CLIENT_ID` |
| Shikimori | shikimori.one → OAuth applications | secret → broker `SHIKIMORI_CLIENT_SECRET` | `SHIKIMORI_CLIENT_ID` |
| Bangumi | bgm.tv → Developer → Applications | secret → broker `BANGUMI_CLIENT_SECRET` | `BANGUMI_CLIENT_ID` |
| Hikka | hikka.io → client settings | secret → broker `HIKKA_CLIENT_SECRET` | `HIKKA_CLIENT_REFERENCE` |
| Kitsu | – | no OAuth sign-in for apps: sign-in on kitsu.app in the in-app web view, the website's OAuth session is verified and taken over | – |
| MangaUpdates | – | no OAuth: sign-in on mangaupdates.com in the in-app web view, the site's session JWT (cookie) is verified against `/v1/account/profile` and used as `Bearer` | – |

The settings are empty in the repository, so a build made without them still works: services that need no
application (Kitsu, MangaUpdates) connect, the others show *Not available in this build* with the reason.
For a URL in an `.xcconfig` write the scheme as `https:/$()/broker.example.com` (`//` starts a comment there).

Developer override (tests, experiments): `TrackingManager::set_client` stores a client for a service in the secret
store and takes precedence over the build's application; the app offers no UI for it.

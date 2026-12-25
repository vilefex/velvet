<sub>[← README](../README.md) · [Features](FEATURES.md) · [Sources](SOURCES.md) · [Extensions](EXTENSIONS.md) · [Architecture](ARCHITECTURE.md) · [Tracker apps](TRACKER_APPS.md)</sub>

# ✨ Features

[Tracking](#-tracking-services) · [Backups](#-backups) · [Offline downloads](#-offline-downloads) ·
[Browse filters](#-browse-filters) · [Background updates](#-background-library-updates) · [Database](#-database-migrations)

## 🔄 Tracking services

`core/src/tracking/` - one `Tracker` client per service plus a `TrackingManager`. UI: *More → Tracking*
(`ios/Velvet/UI/Tracking/`).

**Connecting is one tap.** *Tracking* lists the eight services with logo and state. Tapping a service that is not
connected opens the service's own website in Velvet's in-app web view (`WKWebView`). OAuth services return through
`velvet://auth/<service>`; then the account is stored and the library is linked automatically (exact title matches,
existing progress imported). Velvet has no login form of its own and never sees a password.

| Service | Sign-in (in-app web view) | Application credentials |
|---|---|---|
| MangaBaka | OAuth 2.0 code + PKCE (S256), refresh token | public client ID in the build |
| MyAnimeList | OAuth 2.0 code + PKCE (plain), refresh token | public client ID in the build (app type *other*, no secret) |
| AniList | OAuth 2.0 implicit grant (token in the URL fragment) | public client ID in the build |
| Kitsu | sign in on kitsu.app, the site's session token is verified and taken over | none needed |
| MangaUpdates | sign in on mangaupdates.com, the session JWT cookie is verified and taken over | none |
| Shikimori | OAuth 2.0 code, refresh token | client ID in the build, **secret on the token broker** |
| Bangumi | OAuth 2.0 code, refresh token | client ID in the build, **secret on the token broker** |
| Hikka | request reference → token | client reference in the build, **secret on the token broker** |

* **Application credentials** are Velvet's own, not the user's. Public client IDs are compiled into `Info.plist`
  from `ios/Config/TrackerApps.xcconfig` / CI secrets and handed to the core at launch
  (`configureTrackerApps`). Client *secrets* are never part of the app: Shikimori, Bangumi and Hikka exchange and
  refresh tokens through the stateless [token broker](../server/token-broker/README.md), which adds the secret
  server-side. How to register the applications: [TRACKER_APPS.md](TRACKER_APPS.md). Without a registered
  application every service still connects through the service's own website (Hikka: the site's token, MangaBaka: a
  personal access token created with the site session, AniList / MyAnimeList: an application created for the user's
  account on the site); only Shikimori and Bangumi need the registered application plus the broker.
* **Security of the flow.** The core generates `state` and the PKCE verifier per attempt, accepts a callback only for
  an attempt it started (once), rejects a missing or different `state`, and surfaces provider errors.
* **Tokens** are stored only in the iOS Keychain (`KeychainSecretStore` implements the core's `SecretStore`).
  SQLite keeps account names and links, never credentials; backups never contain them.
* **Account states.** Connected, *session expired* (with the reason from the service) and signed out. Tokens are
  refreshed before expiry and once after a rejected request; at launch tokens that expire within three days are renewed
  (`track_refresh_sessions`) and dead sessions are flagged so the user is told before a sync fails. A flagged account
  can be reconnected with one tap (the same account is updated, links are kept) or disconnected.
* **Several accounts** per service (*Add another account* opens the login page without shared cookies); a title can be
  linked to one entry per account. Disconnecting removes the token and the account's links, never the tracker list.
* **Linking** searches the service, imports the progress that already exists on the tracker (chapters up to it
  become read) and pushes local progress that is ahead. *Link library and import progress* (also run right after
  connecting) matches favourites whose title equals a search result exactly.
* **Sync rules.** Progress: the highest value wins, a tracker's progress is lowered only when you choose so (see below). Status / score:
  three-way merge against the snapshot of the last sync; a change on one side is applied to the other, a change on
  both sides is reported as a conflict and resolved by `tracking.conflict_policy` (`remote` default, `local`).
  Reading a *plan to read* title starts it; reaching the known last chapter completes it.
* **Chapters read.** Marking chapter 20 read also marks everything before it; marking chapter 15 unread also clears
  everything after it. A lowered position is stored (`tracker_entry.progress_override`) until each tracker has it,
  so a sync cannot bring the old marks back.
* **All trackers at once.** The title's *Tracking* page sets chapters read, status and score for every linked
  tracker; search results are shown as a cover grid.
* **Automatic updates** run after chapters are marked as read. Failures (offline, server errors) leave the entry
  `dirty`; it is retried at launch, on returning to the foreground, when the network comes back (`NWPathMonitor`),
  after library updates and by the background task.

## 💾 Backups

`.velvetbackup` = ZIP with `manifest.json` (format name, **format version**, counts, SHA-256 of `data.json` and of
each offline page), `data.json` and optionally `downloads/<n>/NNNN.img`. Restore verifies the whole file, saves the
current library to `backups/before-restore-*.velvetbackup`, stages offline pages, then applies the database
changes in one transaction (a failure changes nothing). *Merge* never removes anything and never turns a read chapter
unread; *Replace* swaps library, categories, history and tracker links. Settings whose key looks like a token / secret /
password are neither exported nor restored.

## ⬇️ Offline downloads

`core/src/downloads.rs`, UI in `ios/Velvet/UI/Downloads/`. Pages go to
`<Application Support>/Velvet/downloads/<manga>/<chapter>/NNNN.img` (excluded from iCloud backups, not touched by
*Clear image cache*); the cover of each title is kept in `downloads/covers/<manga>.img`. A persisted queue (`download`
table) drives one worker (one chapter at a time, four pages in parallel).

* **Per chapter.** Every row of a title page has a download control that shows the state (queued, progress ring,
  paused, failed, downloaded) and a menu for the actions that fit it: pause, resume, retry, cancel, delete. *Download →
  Select chapters…* switches the list into selection mode to download or remove many chapters at once; the menu also
  has the *next 5/10 unread*, *all unread* and *all* shortcuts. Chapters are independent: nothing requires the whole title.
* **Robustness.** Pages already on disk are never fetched again (empty leftovers are discarded; pages are written to
  `.part` files and renamed). The queue survives restarts (running chapters are queued again). Failures carry a
  readable reason: a page the source no longer has, a server error, *no connection* (retried automatically when the
  network returns) and *not enough storage* (the queue is paused so nothing else fails the same way).
* **Library.** The *Downloads* tab lists the titles that have downloaded chapters or downloads in progress
  (`downloads_library`): cover, full title, chapter count and state. Cards are keyed by the stored title row
  (`source_id` + url), so two editions with the same name from different sources stay separate. A card opens the
  regular title page (`MangaDetailViewController(downloadsOnly: true)`: same header, rows, gestures and tracking
  button) limited to the chapters that are downloaded or downloading, with progress, delete per chapter (swipe) and for
  the whole title (menu); finished chapters are read offline. *Queue* shows everything that is not finished.
* **Reading.** A downloaded chapter opens in the regular reader (`downloaded_chapters` supplies the chapter list so
  previous / next move between chapters on the device). `chapter_pages` serves a completely downloaded chapter as
  `file://` pages and `fetch_image` resolves only paths inside the downloads directory, so reading, covers and page
  navigation need no network and no installed extension.
* **Persistence.** Chapters that were downloaded stay in the database even if the source later drops them from its
  list (`sync_chapters` keeps them), and the cover copy is independent of the image cache.

## 🔍 Browse filters

See *Browse filters* in [EXTENSIONS.md](EXTENSIONS.md). Selections are saved per source (`source_filter` table),
validated against the filters the source currently offers, and restored from backups.

## 🌙 Background library updates

`BackgroundUpdater.swift` registers a `BGAppRefreshTask` and a `BGProcessingTask` (network required), reschedules
on every run and when the app enters the background, and runs the core's `updateLibrary()`. The core allows a
single update at a time (`Busy` otherwise), `cancelLibraryUpdate()` is called from the expiration handler, and an
offline start is detected (`NWPathMonitor` before, `UpdateSummary.offline` after) so it is retried instead of
counted as failures.

## 🗄 Database migrations

`PRAGMA user_version` 4 adds `tracker_account` / `tracker_entry`, 5 adds `download` / `source_filter`, 6 adds
`download.completed_at` and `tracker_account.last_error`, 7 adds `tracker_entry.progress_override`.
Existing databases are upgraded in place (`migrations_upgrade_a_v3_database_without_losing_data`,
`v6_keeps_existing_downloads_and_accounts`).

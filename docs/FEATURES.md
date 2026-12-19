# Tracking, backups, downloads, filters, background updates

## Tracking services

`core/src/tracking/` - one `Tracker` client per service plus a `TrackingManager`.

| Service | Sign-in | App credentials needed |
|---|---|---|
| MangaBaka | OAuth 2.0 code + PKCE (S256), refresh token | client ID (public client) |
| MyAnimeList | OAuth 2.0 code + PKCE (plain), refresh token | client ID (+ secret if the app type has one) |
| AniList | OAuth 2.0 implicit grant (token in the URL fragment) | client ID |
| Kitsu | password grant, refresh token | none (public client from the Kitsu docs) |
| MangaUpdates | username + password → session token | none |
| Shikimori | OAuth 2.0 code, refresh token | client ID + secret |
| Bangumi | OAuth 2.0 code, refresh token | client ID + secret |
| Hikka | client reference → token exchange with the client secret | client reference + secret |

* **App credentials.** Services that need an OAuth application cannot be shipped with someone else's ID.
  Register an application on the service with the redirect URI `velvet://auth/<service>` (shown in the app)
  and either enter the ID in *More → Tracking → Application*, or inject it at build time through the
  `MANGABAKA_CLIENT_ID`, `MAL_CLIENT_ID`, … build settings / CI secrets (see `ios/project.yml`).
* **Tokens** are stored only in the iOS Keychain (`KeychainSecretStore` implements the core's `SecretStore`).
  SQLite keeps account names and links, never credentials; backups never contain them.
* **Several accounts** per service; a title can be linked to one entry per account.
* **Linking** searches the service, imports the progress that already exists on the tracker (chapters up to it
  become read) and pushes local progress that is ahead. *Link library automatically* matches favourites whose
  title equals a search result exactly.
* **Sync rules.** Progress: the highest value wins, a tracker's progress is never lowered. Status / score:
  three-way merge against the snapshot of the last sync; a change on one side is applied to the other, a change on
  both sides is reported as a conflict and resolved by `tracking.conflict_policy` (`remote` default, `local`).
  Reading a *plan to read* title starts it; reaching the known last chapter completes it.
* **Automatic updates** run after chapters are marked as read. Failures (offline, server errors) leave the entry
  `dirty`; it is retried at launch, on returning to the foreground, after library updates and by the background task.
* **Token refresh** happens before expiry and once after a rejected request; a dead refresh token marks the
  account *needs sign-in*.

## Backups

`.velvetbackup` = ZIP with `manifest.json` (format name, **format version**, counts, SHA-256 of `data.json` and of
each offline page), `data.json` and optionally `downloads/<n>/NNNN.img`. Restore verifies the whole file, saves the
current library to `backups/before-restore-*.velvetbackup`, stages offline pages, then applies the database
changes in one transaction (a failure changes nothing). *Merge* never removes anything and never turns a read chapter
unread; *Replace* swaps library, categories, history and tracker links. Settings whose key looks like a token / secret /
password are neither exported nor restored.

## Offline downloads

`core/src/downloads.rs`. Pages go to `<Application Support>/Velvet/downloads/<manga>/<chapter>/NNNN.img`
(excluded from iCloud backups, not touched by *Clear image cache*). A persisted queue (`download` table) drives one
worker (one chapter at a time, four pages in parallel); pause, resume, cancel, retry and delete are per chapter or
global; pages already on disk are never fetched again. `chapter_pages` serves a completely downloaded chapter as
`file://` pages and `fetch_image` resolves only paths inside the downloads directory, so the reader works without any
network access (even with the source removed).

## Browse filters

See *Browse filters* in [EXTENSIONS.md](EXTENSIONS.md). Selections are saved per source (`source_filter` table),
validated against the filters the source currently offers, and restored from backups.

## Background library updates

`BackgroundUpdater.swift` registers a `BGAppRefreshTask` and a `BGProcessingTask` (network required), reschedules
on every run and when the app enters the background, and runs the core's `updateLibrary()`. The core allows a
single update at a time (`Busy` otherwise), `cancelLibraryUpdate()` is called from the expiration handler, and an
offline start is detected (`NWPathMonitor` before, `UpdateSummary.offline` after) so it is retried instead of
counted as failures.

## Database migrations

`PRAGMA user_version` 4 adds `tracker_account` / `tracker_entry`, 5 adds `download` / `source_filter`.
Existing databases are upgraded in place (`migrations_upgrade_a_v3_database_without_losing_data`).

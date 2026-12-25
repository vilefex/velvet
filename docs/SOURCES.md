<sub>[← README](../README.md) · [Features](FEATURES.md) · [Sources](SOURCES.md) · [Extensions](EXTENSIONS.md) · [Architecture](ARCHITECTURE.md) · [Tracker apps](TRACKER_APPS.md)</sub>

# 🌐 Ready-made sources

`extensions/` is a repository of JavaScript (QuickJS) extensions. In the app open
*Browse → Extensions → +* and add:

```text
https://raw.githubusercontent.com/vilefex/velvet/main/extensions/index.json
```

In a fork, replace `vilefex` with your user name.

> [!NOTE]
> Velvet ships no content. Use these sources only where the sites' terms allow it.

## 🇬🇧 English

| Source | How it works | Notes |
|---|---|---|
| **MangaDex** | official JSON API | sends a non-browser `User-Agent` (the API rejects browser UAs); external-only chapters are hidden |
| **MangaPill** | HTML | popular = home-page *Trending*, latest = *Recent chapters*; no chapter dates on the site |
| **Weeb Central** | HTML (HTMX fragments) | |

## 🇷🇺 Russian

| Source | How it works | Notes |
|---|---|---|
| **MangaLib** | LibGroup API (`api.cdnlibs.org`, falls back to `api.mangalib.me` / `api.cdnrulib.link` / `api2.mangalib.me`) | anonymous: paid chapters are skipped; every translator (branch) is listed, pick one in the app |
| **Senkuro** | GraphQL (`api.senkuro.com`) | chapters, pages and *Latest* come from the queries the site itself uses (the older "tachiyomi" chapter endpoint serves a stale cache) |
| **InkStory** | TanStack server functions + seroval | page images are XOR-obfuscated and decoded by the core (`net.rs`); every translator is listed |
| **MangaBuff** | HTML | chapters older than the newest 100 need a CSRF `POST` (the session cookie comes from the core's cookie jar); behind DDoS-Guard: solve the check via *Open browser* |
| **COM-X** | HTML + `window.__DATA__` | behind the DLE guard (`/_c?t=…`): solve it once via *Open browser*; mirrors `com-x.life` / `ru.com-x.life` |
| **Remanga** | v2 JSON API (`api.remanga.org`) | paid chapters are skipped, only the main translation branch is listed |
| **MangaPoisk** | HTML | |
| **ReadManga** | GroupLe catalog API + HTML | `MIRRORS` at the top of `source.js` are tried in order (`a.zazaza.me`, `1.readmanga.club`, …); readers answer HTTP 404 with a full body, which is accepted |

The English sources and InkStory were exercised against the live sites. The other Russian sites were ported
from the maintained open-source Mihon extensions and are not reachable from every network (Cloudflare,
DDoS-Guard, geo-blocks), so selectors may need a tweak when a site changes its layout.

## ⚙️ Source settings

Every source has a gear in its top right corner:

| Item | What it does |
|---|---|
| **Domain** | One of the manifest's `domains` or a custom one. The core rewrites the extension's hosts (sub-domains included) in requests and image URLs; title and chapter keys keep the manifest's host. |
| **Open browser** | The built-in browser on the source's site, for registration and sign-in. |
| **Account** | Imports the account's lists into library categories: directly for Senkuro and MangaDex, from an opened bookmarks page for every source. |

### Extension hooks (all optional)

* manifest `domains` and `icon`;
* `linkToUrl(href)` returns the key of a title link;
* `accountScript()` returns the body of an async function that runs **in the signed-in site page** and returns
  `JSON.stringify({username, lists: [{name, items: [{url, title, cover_url}]}]})` or `{error}`.

> [!WARNING]
> `accountScript()` sees the site session. Only install extensions from repositories you trust.

## Core behaviour that sources rely on

* **Cookie jar:** cookies persist between calls (session and CSRF cookies, `mtr` on GroupLe, anti-bot clearance).
* **User-Agent:** a plain mobile Safari. MangaDex hosts (API, covers, MangaDex@Home) get an API-style agent
  because they bounce browser agents to a bot challenge.
* **InkStory images:** `static.inuko.me` files with an `x` at index 14 of the UUID name are de-obfuscated
  (repeating XOR key) while they are downloaded.
* **Translators:** see [*Translators (`alt`)*](EXTENSIONS.md#translators-alt).

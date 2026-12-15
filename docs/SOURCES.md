# Ready-made sources

`extensions/` is a repository of JavaScript (QuickJS) extensions. In the app:
*Browse → Extensions → +* and add `<raw-url-of>/extensions/index.json`
(for example `https://raw.githubusercontent.com/<you>/velvet/main/extensions/index.json`).

| Source | Lang | How it works | Notes |
|--------|------|--------------|-------|
| MangaDex | en | official JSON API | sends a non-browser `User-Agent` (the API rejects browser UAs); external-only chapters are hidden |
| MangaPill | en | HTML | popular = home-page *Trending*, latest = *Recent chapters*; no chapter dates on the site |
| Weeb Central | en | HTML (HTMX fragments) | |
| MangaLib | ru | LibGroup API (`api.cdnlibs.org`, falls back to `api.mangalib.me` / `api.cdnrulib.link` / `api2.mangalib.me`) | anonymous: paid chapters are skipped; every translator (branch) is listed, pick one in the app |
| Senkuro | ru | GraphQL (`api.senkuro.com`) | no "latest" order is exposed, the tab shows popular |
| InkStory | ru | TanStack server functions + seroval | page images are XOR-obfuscated; the core decodes them (`net.rs`). Every translator is listed, pick one in the app |
| MangaBuff | ru | HTML | chapters older than the newest 100 need a CSRF `POST` (session cookie comes from the core's cookie jar). Behind DDoS-Guard: solve the check via *Open browser* |
| COM-X | ru | HTML + `window.__DATA__` | behind the DLE guard (`/_c?t=…`): solve it once via *Open browser*; mirrors `com-x.life` / `ru.com-x.life` |
| Remanga | ru | v2 JSON API (`api.remanga.org`) | paid chapters are skipped, only the main translation branch is listed |
| MangaPoisk | ru | HTML | |
| ReadManga | ru | GroupLe catalog API + HTML | `MIRRORS` at the top of `source.js` are tried in order (`a.zazaza.me`, `1.readmanga.club`, …); readers answer HTTP 404 with a full body, which is accepted |

The English sources and InkStory were exercised against the live sites. The other
Russian sites were ported from the maintained open-source Mihon extensions and are
not reachable from every network (Cloudflare / DDoS-Guard / geo-blocks), so selectors
may need a tweak when a site changes its layout.

Velvet ships no content: use these only where the sites' terms allow it.

## Core behaviour that sources rely on

* **Cookie jar** – cookies persist between calls (session/CSRF cookies, `mtr` on GroupLe, anti-bot clearance).
* **User-Agent** – a plain mobile Safari; MangaDex hosts (API, covers, MangaDex@Home) get an API-style
  agent instead because they bounce browser agents to a bot challenge.
* **InkStory images** – `static.inuko.me` files with an `x` at index 14 of the UUID name are de-obfuscated
  (repeating XOR key) while they are downloaded.
* **Translators** – see *Translators (`alt`)* in `EXTENSIONS.md`.

# Ready-made sources

`extensions/` is a repository of JavaScript (QuickJS) extensions. In the app:
*Browse → Extensions → +* and add `<raw-url-of>/extensions/index.json`
(for example `https://raw.githubusercontent.com/<you>/velvet/main/extensions/index.json`).

| Source | Lang | How it works | Notes |
|--------|------|--------------|-------|
| MangaDex | en | official JSON API | sends a non-browser `User-Agent` (the API rejects browser UAs); external-only chapters are hidden |
| MangaPill | en | HTML | popular = home-page *Trending*, latest = *Recent chapters*; no chapter dates on the site |
| Weeb Central | en | HTML (HTMX fragments) | |
| MangaLib | ru | LibGroup API (`api.cdnlibs.org`) | anonymous: paid and login-only chapters are skipped |
| Senkuro | ru | GraphQL (`api.senkuro.com`) | no "latest" order is exposed, the tab shows popular |
| InkStory | ru | TanStack server functions + seroval | pages whose file name has `x` at index 14 are XOR-obfuscated and need an image hook in the core |
| MangaBuff | ru | HTML | chapters older than the newest 100 need a CSRF `POST`; if it fails only the newest 100 are listed |
| COM-X | ru | HTML + `window.__DATA__` | if the DLE guard page appears, open the site once in a browser |
| Remanga | ru | v2 JSON API (`api.remanga.org`) | paid chapters are skipped, only the main translation branch is listed |
| MangaPoisk | ru | HTML | |
| ReadManga | ru | GroupLe catalog API + HTML | `BASE` at the top of `source.js` is a mirror (`a.zazaza.me`); change it if blocked |

The English sources and InkStory were exercised against the live sites. The other
Russian sites were ported from the maintained open-source Mihon extensions and are
not reachable from every network (Cloudflare / DDoS-Guard / geo-blocks), so selectors
may need a tweak when a site changes its layout.

Velvet ships no content: use these only where the sites' terms allow it.

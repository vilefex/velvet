<sub>[← README](../README.md) · [Features](FEATURES.md) · [Sources](SOURCES.md) · [Extensions](EXTENSIONS.md) · [Architecture](ARCHITECTURE.md) · [Tracker apps](TRACKER_APPS.md)</sub>

# 🧩 Writing Velvet extensions

An extension is a **manifest** (JSON) plus, for `js` and `wasm`, an **entry** file.
## Contents

[Repository](#repository) · [Manifest](#manifest) · [Declarative](#declarative) · [JavaScript](#javascript-quickjs) ·
[WebAssembly](#webassembly) · [Translators](#translators-alt) · [Browser checks](#browser-checks-verifyurl) ·
[Settings and 18+](#settings-and-18-content) · [Filters](#browse-filters)

## Repository

Install an extension in the app via *Browse → Extensions → +* using the manifest URL, or point
the app at a repository `index.json`:

```json
[{ "id": "example.js", "name": "Example", "lang": "en", "version": 1,
   "manifest_url": "example-js/manifest.json" }]
```

Relative URLs are resolved against the file that references them.

## Manifest

| field | meaning |
|-------|---------|
| `id` | `[A-Za-z0-9._-]`, unique |
| `name`, `lang`, `version`, `base_url` | metadata (`base_url` is also sent as `Referer` for images) |
| `kind` | `declarative`, `js` or `wasm` |
| `entry` | script / module URL (`js`, `wasm`) |
| `declarative` | selector rules (`declarative`) |
| `supports_latest` | show the *Latest* tab (default `true`) |

## Declarative

CSS-selector rules, no code. Value syntax: `css@attr`.

* `"h1"` – text of the first `h1` below the item
* `"a.t@href"` – attribute of the first match
* `"@src"` – attribute of the item itself

Paths may contain `{page}` (1-based) and `{query}`. See
`examples/extensions/example-declarative`.

## JavaScript (QuickJS)

Define these globals (synchronous, return JSON-able values):

| function | returns |
|----------|---------|
| `popularManga(page)`, `latestUpdates(page)` | `{ mangas: [...], has_next }` |
| `searchManga({ query, page })` | same |
| `mangaDetails(url)` | manga object |
| `chapterList(url)` | `[{ url, name, number?, scanlator?, date_upload? }]` (newest first) |
| `pageList(chapterUrl)` | `["https://…/1.jpg", …]` |

Host API: `velvet.fetch(urlOrRequest)`, `velvet.select(html, css)`, `velvet.log(...)`, `velvet.settings`, `velvet.adult`.
Every call runs in a fresh sandbox with a 64 MiB heap and a 60 s time limit.
Manga objects: `{ url, title, cover_url?, author?, artist?, description?, genres?, status? }`
where `status` is `ongoing | completed | hiatus | cancelled | unknown`.

## WebAssembly

Guest exports

* `memory`
* `alloc(len: i32) -> i32`
* `call(method_ptr: i32, method_len: i32, args_ptr: i32, args_len: i32) -> i64`
  – `method` is one of the JS function names above, `args` is JSON; return
  `(result_ptr << 32) | result_len` (JSON), or `0` on failure.

Host import (module `velvet`)

* `fetch(req_ptr: i32, req_len: i32) -> i64` – request JSON
  `{url, method?, headers?, body?}`; the host allocates the response JSON inside
  the guest via `alloc` and returns it packed the same way (`0` = failure).

The module is interpreted with a fuel budget of 2·10⁹ instructions per call.

## Translators (`alt`)

`chapterList` may return **every translator's upload** of a chapter. Mark the one that should be shown by
default (the site's main translator) as usual and every other upload of the same chapter with
`"alt": true`. `scanlator` carries the translator's name. The app lists only non-`alt` chapters until the
reader picks a translator on the title page (*Translator*), after which only that translator's chapters are
shown (library counts, updates and the reader's next/previous follow the choice).

## Browser checks (`[[verify:URL]]`)

Some sites sit behind an anti-bot page that only a real browser can pass. Throw an error whose message
ends with `[[verify:https://site/]]`; the app strips the marker and offers **Open browser**. The cookies
obtained there are handed to the HTTP client (which also keeps a cookie jar between calls), so the next
request goes through.

## Settings and 18+ content

*More → Show 18+ content* is stored in the core and handed to every call: `velvet.adult` is `true` when it is on,
`velvet.settings` holds all stored settings (strings; the switch itself is `settings.adult === "1"`). Extensions are
expected to list and open adult titles only when it is on (MangaLib adds SlashLib/HentaiLib, MangaDex adds
`pornographic`, MangaBuff adds its 18+ list, Senkuro adds the adult site Senkognito, InkStory adds the adult site PureManga, ReadManga adds the 18+ GroupLe site SeiManga).
Extensions that merge a sister site tag its titles and chapters with a URL prefix (`g~`, `pm~`, `/sei~`) so later calls know which host to ask.
If a site only shows 18+ pages to signed-in users, throw an error that ends with `[[verify:https://site/login]]` (see *Browser checks*) instead of a plain 404 message. Extensions may define their own keys, e.g.
MangaLib reads `ru.mangalib.token` (an access token, needed to read SlashLib/HentaiLib chapters). From Swift:
`core.adultEnabled()`, `core.setAdultEnabled(enabled:)`, `core.setting(key:)`, `core.setSetting(key:value:)`.

## Browse filters

An extension may describe filters; Velvet renders them in Browse, remembers the choice per source and
sends it back with every search. Extensions without filters need no change.

* **JS / Wasm**: implement `getFilters()` returning an array of
  `{ id, name, kind, options: [{ value, name }], default_value, default_ascending }` where `kind` is one of
  `header`, `text`, `checkbox`, `select`, `multi_select`, `tri_state`, `sort`.
  `searchManga({ query, page, filters })` then receives `filters`, an array of
  `{ id, values: [...], excluded: [...], ascending }` (only filters the user touched; the key is absent when
  nothing is selected, exactly like before filters existed). Values are validated against `options` first.
* **Declarative**: add `filters` (same objects plus `param` = query parameter, `exclude_param` for
  `tri_state`) and optionally `filter_path` (used when only filters, no text, are selected) to the rules.


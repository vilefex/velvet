// MangaLib (Russian) - LibGroup JSON API.
//
// 18+: with "Show 18+ content" on (More -> Settings) the catalogue also covers the sister sites that
// share this API - SlashLib (site 2) and HentaiLib (site 4). Their titles are tagged `s<site>:` in the
// URL (`s4:566--toukyou-kushu`) because the API answers 404 unless the `Site-Id` header matches the
// title's site. Reading chapters of those two sites needs an account: paste the access token into
// More -> Settings -> "MangaLib token" (browser localStorage key `auth` -> token.access_token).
//
// Translators: a chapter can exist in several "branches" (one per translator team). All open
// branches are listed; the site's default branch is the default entry, the others are marked
// `alt` and can be picked in the app (title page -> Translator).
//
// Paid chapters are skipped. The API serves at most 20 pages (1200 titles) per query, so the
// popular list continues with another sort order after page 20 (duplicates are dropped by the app).
var APIS = ["https://api.cdnlibs.org", "https://api.lib.social", "https://api.mangalib.me", "https://api.cdnrulib.link", "https://api2.mangalib.me"];
var HOSTS = { 1: "https://mangalib.me", 2: "https://slashlib.me", 4: "https://hentailib.me" };
var ADULT_SITES = [2, 4];
var IMG_SERVERS = ["compress", "main", "secondary", "download"]; // tried in this order
var TOKEN_KEY = "ru.mangalib.token";
// the API stops after 20 pages per query: continue with another order (60 titles per page)
var SORTS = [["rating_score", "desc"], ["rating_score", "asc"], ["name", "asc"], ["name", "desc"],
  ["created_at", "desc"], ["created_at", "asc"], ["views", "desc"], ["views", "asc"]];
var PAGES_PER_QUERY = 20;

function settings() { return (typeof velvet !== "undefined" && velvet.settings) || {}; }
function adult() { return settings().adult === "1"; }
function token() { return String(settings()[TOKEN_KEY] || "").replace(/^\s*Bearer\s+/i, "").trim(); }
function sites() { return adult() ? [1].concat(ADULT_SITES) : [1]; }

// "s4:slug" -> { site: 4, rest: "slug" }; plain "slug" is MangaLib (site 1)
function split(u) {
  var m = /^s(\d+):(.*)$/.exec(u);
  return m ? { site: parseInt(m[1], 10), rest: m[2] } : { site: 1, rest: u };
}
function tag(site, rest) { return site === 1 ? rest : "s" + site + ":" + rest; }

function headers(site) {
  var host = HOSTS[site] || HOSTS[1];
  var h = { "Accept": "application/json", "Site-Id": String(site), "Referer": host + "/", "Origin": host };
  if (token()) h["Authorization"] = "Bearer " + token();
  return h;
}

// The API lives on several domains and some of them are blocked in some regions (403 DDoS-Guard,
// 5xx, timeouts), so every domain is tried before giving up.
function api(path, site) {
  site = site || 1;
  var lastErr = null;
  for (var i = 0; i < APIS.length; i++) {
    var res;
    try { res = velvet.fetch({ url: APIS[i] + path, headers: headers(site) }); } catch (e) { lastErr = e; continue; }
    if (res.status === 419 || res.status === 401) throw new Error("MangaLib: нужна авторизация (HTTP " + res.status + "). Проверьте токен в Ещё → Настройки");
    if (res.status === 404) throw new Error("MangaLib: не найдено (404)" + (site !== 1 && !token() ? ". Для SlashLib/HentaiLib нужен токен: Ещё → Настройки → Токен MangaLib" : ""));
    var ok = res.status < 400 && res.body && res.body.charAt(0) === "{";
    if (!ok) { lastErr = new Error("MangaLib: HTTP " + res.status + " (" + APIS[i].replace("https://", "") + ")"); continue; }
    return JSON.parse(res.body);
  }
  throw lastErr || new Error("MangaLib: API недоступен");
}

function title(m) { return m.rus_name || m.name || m.eng_name || m.slug_url; }

function coverOf(m) { var c = m.cover; return c ? (c.default || c.md || c.thumbnail || null) : null; }

function toManga(m, site) {
  return { url: tag(m.site || site || 1, m.slug_url), title: title(m), cover_url: coverOf(m) };
}

function more(j, list) {
  var meta = j.meta || {};
  if (typeof meta.has_next_page === "boolean") return meta.has_next_page;           // simple pagination
  if (j.links && j.links.next) return true;                                         // Laravel links
  if (meta.last_page) return (meta.current_page || 1) < meta.last_page;
  return list.length >= (meta.per_page || 60);                                      // last resort: a full page
}

// Catalogue (popular / search). `block` picks the sort order, see SORTS. The `Site-Id` header decides
// which site the API answers for, so every enabled site is queried on its own and the lists are interleaved.
function interleave(lists) {
  var out = [], i = 0, left = true;
  while (left) {
    left = false;
    lists.forEach(function (l) { if (i < l.length) { out.push(l[i]); left = true; } });
    i++;
  }
  return out;
}

function catalogue(page, query) {
  var block = Math.floor((page - 1) / PAGES_PER_QUERY);
  var p = ((page - 1) % PAGES_PER_QUERY) + 1;
  if (block >= SORTS.length) return { mangas: [], has_next: false };
  var sort = SORTS[block];
  var lists = [], next = false;
  sites().forEach(function (site) {
    var path = "/api/manga?site_id[]=" + site + "&sort_by=" + sort[0] + "&sort_type=" + sort[1] + "&page=" + p +
      (query ? "&q=" + encodeURIComponent(query) : "");
    try {
      var j = api(path, site);
      var list = j.data || [];
      lists.push(list.map(function (m) { return toManga(m, site); }));
      if (p < PAGES_PER_QUERY ? more(j, list) : (!query && block + 1 < SORTS.length && list.length > 0)) next = true;
    } catch (e) { if (site === 1) throw e; /* an optional site being down must not break the list */ }
  });
  return { mangas: interleave(lists), has_next: next };
}

function popularManga(page) { return catalogue(page, null); }
function searchManga(args) { return catalogue(args.page, args.query); }

// "Latest" is per site (the Site-Id header selects it); with 18+ on the sites are interleaved.
function latestUpdates(page) {
  var lists = [], next = false;
  sites().forEach(function (site) {
    try {
      var j = api("/api/latest-updates?page=" + page, site);
      var l = (j.data || []).map(function (m) { return toManga(m, site); });
      lists.push(l);
      if (more(j, j.data || [])) next = true;
    } catch (e) { if (site === 1) throw e; /* an optional site being down must not break the list */ }
  });
  return { mangas: interleave(lists), has_next: next };
}

// ProseMirror-like JSON -> plain text
function plain(node) {
  if (node === null || node === undefined) return "";
  if (typeof node === "string") return node;
  if (Array.isArray(node)) return node.map(plain).join("");
  if (node.type === "text") return node.text || "";
  if (node.type === "hardBreak") return "\n";
  var inner = plain(node.content);
  return node.type === "paragraph" ? inner + "\n" : inner;
}

function names(list) { return (list || []).map(function (x) { return x.name; }).join(", ") || null; }

function mangaDetails(url) {
  var u = split(url);
  var q = ["eng_name", "otherNames", "summary", "rate", "genres", "tags", "authors", "artists", "manga_status_id", "status_id"]
    .map(function (f) { return "fields[]=" + f; }).join("&");
  var m = api("/api/manga/" + u.rest + "?" + q, u.site).data;
  var status = (m.status && m.status.label) || "";
  var scan = (m.scanlateStatus && m.scanlateStatus.label) || "";
  var st = "unknown";
  if (/Онгоинг|Продолжается|Выходит/.test(status + " " + scan)) st = "ongoing";
  else if (/Завершён|Вышло/.test(status + " " + scan)) st = "completed";
  else if (/Приостановлен|Заморожен/.test(status + " " + scan)) st = "hiatus";
  else if (/прекращён|Заброшен/.test(status + " " + scan)) st = "cancelled";
  var genres = [];
  if (m.type && m.type.label) genres.push(m.type.label);
  if (m.ageRestriction && m.ageRestriction.label) genres.push(m.ageRestriction.label);
  (m.genres || []).concat(m.tags || []).forEach(function (g) { genres.push(String(g.name).trim()); });
  var d = "";
  if (m.rating && m.rating.average) d += "★ " + m.rating.average + " (голосов: " + m.rating.votes + ")\n";
  if (m.otherNames && m.otherNames.length) d += "Альтернативные названия:\n" + m.otherNames.join(" / ") + "\n\n";
  d += plain(m.summary).trim();
  var out = toManga(m, u.site);
  out.url = url;
  out.author = names(m.authors);
  out.artist = names(m.artists);
  out.description = d || null;
  out.genres = genres;
  out.status = st;
  return out;
}

function isOpen(b) { return !(b.restricted_view && b.restricted_view.is_open === false); } // false = paid

function teamName(b) {
  var t = (b.teams || []).map(function (x) { return x.name; }).filter(Boolean).join(", ");
  return t || (b.user ? b.user.username : null) || null;
}

function chapterList(url) {
  var u = split(url);
  var list = api("/api/manga/" + u.rest + "/chapters", u.site).data || [];

  // the site's default translator ("branch") when a title has several
  var branched = list.some(function (c) { return (c.branches || []).length > 1; });
  var defaultBranch = null;
  if (branched) {
    try {
      var br = api("/api/branches/" + u.rest.split("-")[0], u.site).data || [];
      if (br.length) defaultBranch = br[0].id;
    } catch (e) { /* fall back to the first branch of each chapter */ }
  }

  var groups = [];
  list.forEach(function (c) {
    var open = (c.branches || []).filter(isOpen);
    if (!open.length) return;
    // default entry: the site's default branch if it translated this chapter, else the first open one
    var primary = open.filter(function (b) { return defaultBranch !== null && b.branch_id === defaultBranch; })[0] || open[0];
    var ordered = [primary].concat(open.filter(function (b) { return b !== primary; }));
    var n = "Том " + c.volume + ". Глава " + c.number + (c.name ? " - " + c.name : "");
    groups.push(ordered.map(function (b, i) {
      return {
        url: tag(u.site, u.rest + "/chapter?" + (b.branch_id ? "branch_id=" + b.branch_id + "&" : "") +
          "volume=" + encodeURIComponent(c.volume) + "&number=" + encodeURIComponent(c.number)),
        name: n,
        number: parseFloat(c.number),
        scanlator: teamName(b),
        date_upload: Date.parse(b.created_at) || 0,
        alt: i > 0
      };
    }));
  });
  groups.reverse(); // the API is oldest-first, the app wants newest-first
  // the app keys chapters by URL: two uploads with the same URL would overwrite each other
  var seen = {};
  return [].concat.apply([], groups).filter(function (c) {
    if (seen[c.url]) return false;
    seen[c.url] = true;
    return true;
  });
}

function imageServers(site) {
  var d = api("/api/constants?fields[]=imageServers", site).data;
  var servers = (d.imageServers || []).filter(function (s) {
    var ids = s.site_ids;
    var arr = Array.isArray(ids) ? ids : Object.keys(ids || {}).map(function (k) { return ids[k]; });
    return arr.indexOf(site) >= 0 && s.url;
  });
  var ordered = [];
  IMG_SERVERS.forEach(function (id) {
    servers.forEach(function (s) { if (s.id === id) ordered.push(s.url.replace(/\/$/, "")); });
  });
  servers.forEach(function (s) { var u = s.url.replace(/\/$/, ""); if (ordered.indexOf(u) < 0) ordered.push(u); });
  if (!ordered.length) throw new Error("MangaLib: не удалось получить сервер изображений");
  return ordered;
}

// First image server that really serves the first page (a server can be unreachable in some regions).
function pickServer(servers, probePath, site) {
  var referer = (HOSTS[site] || HOSTS[1]) + "/";
  for (var i = 0; i < servers.length; i++) {
    try {
      var r = velvet.fetch({ url: servers[i] + probePath, method: "HEAD", headers: { "Referer": referer, "Accept": "image/*,*/*;q=0.8" } });
      var len = parseInt((r.headers && r.headers["content-length"]) || "1000", 10);
      if (r.status >= 200 && r.status < 300 && len > 600) return servers[i];
    } catch (e) { /* try the next server */ }
  }
  return servers[0];
}

function pageList(chapterUrl) {
  var u = split(chapterUrl);
  var d = api("/api/manga/" + u.rest, u.site).data;
  var pages = (d.pages || []).slice().sort(function (a, b) { return a.slug - b.slug; });
  if (!pages.length) return [];
  var server = pickServer(imageServers(u.site), pages[0].url, u.site);
  return pages.map(function (p) { return server + p.url; });
}

// A title link picked from a page ("import from this page"); returns the title's key or null.
function linkToUrl(href) {
  var m = /^https?:\/\/([^\/]+)\/(?:ru\/)?(?:manga\/)?(\d+--[a-z0-9-]+)\/?(?:[?#].*)?$/i.exec(href);
  if (!m) return null;
  var site = /slashlib/.test(m[1]) ? 2 : /hentailib/.test(m[1]) ? 4 : 1;
  return tag(site, m[2]);
}

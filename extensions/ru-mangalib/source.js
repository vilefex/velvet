// MangaLib (Russian) - LibGroup JSON API. Anonymous access: 18+ and paid chapters are skipped.
//
// Translators: a chapter can exist in several "branches" (one per translator team). All open
// branches are listed; the site's default branch is the default entry, the others are marked
// `alt` and can be picked in the app (title page -> Translator).
var APIS = ["https://api.cdnlibs.org", "https://api.lib.social", "https://api.mangalib.me", "https://api.cdnrulib.link", "https://api2.mangalib.me"];
var SITE = "https://mangalib.me";
var SITE_ID = 1;
var IMG_SERVERS = ["compress", "main", "secondary", "download"]; // tried in this order

var HEADERS = { "Accept": "application/json", "Site-Id": String(SITE_ID), "Referer": SITE + "/", "Origin": SITE };

// The API lives on several domains and some of them are blocked in some regions (403 DDoS-Guard,
// 5xx, timeouts), so every domain is tried before giving up.
function api(path) {
  var lastErr = null;
  for (var i = 0; i < APIS.length; i++) {
    var res;
    try { res = velvet.fetch({ url: APIS[i] + path, headers: HEADERS }); } catch (e) { lastErr = e; continue; }
    if (res.status === 419 || res.status === 401) throw new Error("MangaLib: нужна авторизация (HTTP " + res.status + ")");
    if (res.status === 404) throw new Error("MangaLib: не найдено (404)");
    var ok = res.status < 400 && res.body && res.body.charAt(0) === "{";
    if (!ok) { lastErr = new Error("MangaLib: HTTP " + res.status + " (" + APIS[i].replace("https://", "") + ")"); continue; }
    return JSON.parse(res.body);
  }
  throw lastErr || new Error("MangaLib: API недоступен");
}

function title(m) { return m.rus_name || m.name || m.eng_name || m.slug_url; }

function toManga(m) {
  var c = m.cover;
  return { url: m.slug_url, title: title(m), cover_url: c ? (c.default || c.md || c.thumbnail || null) : null };
}

function listing(path) {
  var j = api(path);
  var list = j.data || [];
  var meta = j.meta || {};
  var more;
  if (typeof meta.has_next_page === "boolean") more = meta.has_next_page;           // simple pagination
  else if (j.links && j.links.next) more = true;                                    // Laravel links
  else if (meta.last_page) more = (meta.current_page || 1) < meta.last_page;
  else more = list.length >= (meta.per_page || 60);                                // last resort: a full page
  return { mangas: list.map(toManga), has_next: more };
}

// An explicit sort keeps the pages consistent (without one the API shuffles by a per-request seed).
function popularManga(page) { return listing("/api/manga?site_id[]=" + SITE_ID + "&sort_by=rating_score&sort_type=desc&page=" + page); }
function latestUpdates(page) { return listing("/api/latest-updates?page=" + page); }
function searchManga(args) {
  return listing("/api/manga?site_id[]=" + SITE_ID + "&page=" + args.page + "&q=" + encodeURIComponent(args.query));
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

function mangaDetails(slug) {
  var q = ["eng_name", "otherNames", "summary", "rate", "genres", "tags", "authors", "artists", "manga_status_id", "status_id"]
    .map(function (f) { return "fields[]=" + f; }).join("&");
  var m = api("/api/manga/" + slug + "?" + q).data;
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
  var out = toManga(m);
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

function chapterList(slug) {
  var list = api("/api/manga/" + slug + "/chapters").data || [];

  // the site's default translator ("branch") when a title has several
  var branched = list.some(function (c) { return (c.branches || []).length > 1; });
  var defaultBranch = null;
  if (branched) {
    try {
      var br = api("/api/branches/" + slug.split("-")[0]).data || [];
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
        url: slug + "/chapter?" + (b.branch_id ? "branch_id=" + b.branch_id + "&" : "") +
          "volume=" + encodeURIComponent(c.volume) + "&number=" + encodeURIComponent(c.number),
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

function imageServers() {
  var d = api("/api/constants?fields[]=imageServers").data;
  var servers = (d.imageServers || []).filter(function (s) {
    var ids = s.site_ids;
    var arr = Array.isArray(ids) ? ids : Object.keys(ids || {}).map(function (k) { return ids[k]; });
    return arr.indexOf(SITE_ID) >= 0;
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
function pickServer(servers, probePath) {
  for (var i = 0; i < servers.length; i++) {
    try {
      var r = velvet.fetch({ url: servers[i] + probePath, method: "HEAD", headers: { "Referer": SITE + "/", "Accept": "image/*,*/*;q=0.8" } });
      var len = parseInt((r.headers && r.headers["content-length"]) || "1000", 10);
      if (r.status >= 200 && r.status < 300 && len > 600) return servers[i];
    } catch (e) { /* try the next server */ }
  }
  return servers[0];
}

function pageList(chapterUrl) {
  var d = api("/api/manga/" + chapterUrl).data;
  var pages = (d.pages || []).slice().sort(function (a, b) { return a.slug - b.slug; });
  if (!pages.length) return [];
  var server = pickServer(imageServers(), pages[0].url);
  return pages.map(function (p) { return server + p.url; });
}

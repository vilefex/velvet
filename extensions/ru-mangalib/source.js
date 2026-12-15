// MangaLib (Russian) - LibGroup JSON API. Anonymous access: 18+ and paid chapters are skipped.
var API = "https://api.cdnlibs.org";
var SITE = "https://mangalib.me";
var SITE_ID = 1;
var IMG_SERVER = "compress"; // "main" | "secondary" | "compress"

function api(path) {
  var res = velvet.fetch({ url: API + path, headers: {
    "Accept": "application/json", "Site-Id": String(SITE_ID),
    "Referer": SITE + "/", "Origin": SITE } });
  if (res.status === 419 || res.status === 401) throw new Error("MangaLib: нужна авторизация (HTTP " + res.status + ")");
  if (res.status >= 400) throw new Error("MangaLib: HTTP " + res.status);
  return JSON.parse(res.body);
}

function title(m) { return m.rus_name || m.name || m.eng_name || m.slug_url; }

function toManga(m) {
  return { url: m.slug_url, title: title(m), cover_url: m.cover ? m.cover.default : null };
}

function listing(path) {
  var j = api(path);
  return { mangas: (j.data || []).map(toManga), has_next: !!(j.meta && j.meta.has_next_page) };
}

function popularManga(page) { return listing("/api/manga?site_id[]=" + SITE_ID + "&page=" + page); }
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

function chapterList(slug) {
  var list = api("/api/manga/" + slug + "/chapters").data || [];
  var out = [];
  list.forEach(function (c) {
    var b = (c.branches || [])[0];
    if (!b) return;
    if (b.restricted_view && b.restricted_view.is_open === false) return; // paid
    var team = b.teams && b.teams[0] ? b.teams[0].name : (b.user ? b.user.username : null);
    var n = "Том " + c.volume + ". Глава " + c.number + (c.name ? " - " + c.name : "");
    out.push({
      url: slug + "/chapter?" + (b.branch_id ? "branch_id=" + b.branch_id + "&" : "") +
        "volume=" + encodeURIComponent(c.volume) + "&number=" + encodeURIComponent(c.number),
      name: n,
      number: parseFloat(c.number),
      scanlator: team,
      date_upload: Date.parse(b.created_at) || 0
    });
  });
  return out.reverse(); // API is oldest-first
}

function imageServer() {
  var d = api("/api/constants?fields[]=imageServers").data;
  var servers = (d.imageServers || []).filter(function (s) {
    var ids = s.site_ids;
    var arr = Array.isArray(ids) ? ids : Object.keys(ids || {}).map(function (k) { return ids[k]; });
    return arr.indexOf(SITE_ID) >= 0;
  });
  var pick = servers.filter(function (s) { return s.id === IMG_SERVER; })[0] || servers[0];
  if (!pick) throw new Error("MangaLib: не удалось получить сервер изображений");
  return pick.url.replace(/\/$/, "");
}

function pageList(chapterUrl) {
  var d = api("/api/manga/" + chapterUrl).data;
  var server = imageServer();
  return (d.pages || []).slice().sort(function (a, b) { return a.slug - b.slug; })
    .map(function (p) { return server + p.url; });
}

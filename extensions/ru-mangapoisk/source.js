// MangaPoisk (Russian) - HTML scraping.
// The site moves between domains (.me is dead, .org redirects to .dev): every mirror is tried in turn
// and the one that answered is remembered for the rest of the call.
var MIRRORS = ["https://mangapoisk.dev", "https://mangapoisk.org", "https://mangapoisk.me"];
var BASE = MIRRORS[0];

function abs(u) {
  if (!u) return null;
  if (u.indexOf("//") === 0) return "https:" + u;
  if (u.indexOf("http") === 0) return u;
  return BASE + (u.charAt(0) === "/" ? "" : "/") + u;
}
function path(u) { return u.replace(/^https?:\/\/[^\/]+/, ""); }
function img(n) { return abs((n.attrs["data-src"] && n.attrs["data-src"].trim()) || n.attrs.src); }

function verifyError(msg) { return new Error("MangaPoisk: " + msg + " [[verify:" + BASE + "/]]"); }

// Takes a path ("/manga?...") or an absolute URL of any mirror.
function get(url) {
  var p = path(url);
  var lastErr = null;
  for (var i = 0; i < MIRRORS.length; i++) {
    var origin = MIRRORS[i];
    var res;
    try { res = velvet.fetch(origin + p); } catch (e) { lastErr = e; continue; } // unreachable mirror: next one
    var m = /^(https?:\/\/[^\/]+)/.exec(res.url || "");
    var b = res.body || "";
    if (b.indexOf("restricted access from your current IP") >= 0) { lastErr = new Error("MangaPoisk: доступ с вашего IP закрыт (гео-блокировка). Нужен другой IP/VPN"); continue; }
    var challenge = /Just a moment|cf-chl|Checking your browser|ddos-guard/i.test(b.substring(0, 4000));
    if (res.status === 403 || res.status === 503 || (challenge && b.indexOf("manga-card") < 0 && b.indexOf("chapter-item") < 0)) {
      BASE = m ? m[1] : origin;
      lastErr = verifyError("сайт требует проверку браузера (HTTP " + res.status + ")");
      continue;
    }
    if (res.status >= 500) { lastErr = new Error("MangaPoisk: HTTP " + res.status); continue; }
    if (res.status >= 400) throw new Error("MangaPoisk: HTTP " + res.status);
    BASE = m ? m[1] : origin; // follow a domain redirect (.org -> .dev)
    return b;
  }
  throw lastErr || new Error("MangaPoisk: сайт недоступен");
}

function catalog(sortBy, page) {
  var body = get("/manga?sortBy=" + encodeURIComponent(sortBy) + "&page=" + page);
  var mangas = velvet.select(body, ".manga-card").map(function (c) {
    var a = velvet.select(c.html, "a")[0];
    var t = a && a.attrs.title;
    if (!t) return null;
    var im = velvet.select(c.html, "a > img")[0];
    return { url: path(a.attrs.href), title: t.split("/")[0].trim(), cover_url: im ? img(im) : null };
  }).filter(Boolean);
  if (!mangas.length && body.indexOf("manga-card") < 0) throw verifyError("каталог не получен (страница-заглушка)");
  var next = velvet.select(body, "ul li").some(function (li) {
    return li.text.indexOf("Вперёд") >= 0 && velvet.select(li.html, "a").length > 0;
  });
  return { mangas: mangas, has_next: next };
}

function popularManga(page) { return catalog("popular", page); }
function latestUpdates(page) { return catalog("-last_chapter_at", page); }

function searchManga(args) {
  if (args.query.length < 3) throw new Error("Запрос должен содержать не менее 3 символов");
  var body = get("/search?q=" + encodeURIComponent(args.query) + "&page=" + args.page);
  var mangas = velvet.select(body, "article.card").map(function (c) {
    var a = velvet.select(c.html, "a.card-about")[0];
    if (!a) return null;
    var t = velvet.select(c.html, "div.post-description p.card-title")[0] || velvet.select(c.html, "a > h2.entry-title")[0];
    if (!t || !t.text) return null;
    var im = velvet.select(c.html, "a > img")[0];
    return { url: path(a.attrs.href), title: t.text.split("/")[0].trim(), cover_url: im ? img(im) : null };
  }).filter(Boolean);
  var next = velvet.select(body, "ul.pagination li a[aria-label*='Вперёд']").some(function (a) { return a.attrs["aria-disabled"] !== "true"; });
  return { mangas: mangas, has_next: next };
}

function mangaDetails(url) {
  var body = get(url);
  var t = velvet.select(body, ".text-base span")[0];
  var desc = velvet.select(body, ".manga-description")[0];
  var spans = velvet.select(body, "span");
  var genreSpan = spans.filter(function (s) { return s.text.indexOf("Жанр:") === 0; })[0];
  var statusSpan = spans.filter(function (s) { return s.text.indexOf("Статус:") === 0; })[0];
  var st = statusSpan ? statusSpan.text : "";
  var cover = velvet.select(body, "img.w-full")[0];
  return {
    url: url,
    title: t ? t.text : "",
    cover_url: cover ? abs(cover.attrs.src) : null,
    description: desc ? desc.text : null,
    genres: genreSpan ? velvet.select(genreSpan.html, "a").map(function (a) { return a.text; }) : [],
    status: st.indexOf("Завершена") >= 0 ? "completed" : st.indexOf("Выпускается") >= 0 ? "ongoing" : "unknown"
  };
}

var MONTHS = { "января": 0, "февраля": 1, "марта": 2, "апреля": 3, "мая": 4, "июня": 5, "июля": 6, "августа": 7, "сентября": 8, "октября": 9, "ноября": 10, "декабря": 11 };

function parseDate(s) {
  s = (s || "").trim();
  var amount = parseInt(s, 10), now = Date.now();
  if (!isNaN(amount)) {
    if (s.indexOf("минут") >= 0) return now - amount * 60000;
    if (s.indexOf("час") >= 0) return now - amount * 3600000;
    if (s.indexOf("дн") >= 0 || s.indexOf("дня") >= 0) return now - amount * 86400000;
  }
  var m = s.match(/(\d{1,2})\s+([а-я]+)\s+(\d{4})/i);
  if (m && MONTHS[m[2].toLowerCase()] !== undefined) return Date.UTC(+m[3], MONTHS[m[2].toLowerCase()], +m[1]);
  return 0;
}

function chapterList(url) {
  var tab = get(url + "?tab=chapters");
  if (tab.indexOf("Главы удалены по требованию правообладателя") >= 0) throw new Error("Лицензировано - нет глав");
  var first = get(url + "/chaptersList");
  var items = function (body) {
    return velvet.select(body, ".chapter-item").map(function (c) {
      var title = velvet.select(c.html, "span.chapter-title")[0];
      var a = velvet.select(c.html, "a")[0];
      if (!title || !a) return null;
      var n = title.text.match(/Глава\s+(\d+(?:\.\d+)?)/i);
      var d = velvet.select(c.html, "span.chapter-date")[0];
      return { url: path(a.attrs.href), name: a.text, number: n ? parseFloat(n[1]) : -1, date_upload: d ? parseDate(d.text) : 0 };
    }).filter(Boolean);
  };
  var out = items(first);
  var last = 1;
  velvet.select(first, "li.page-item").forEach(function (li) { var n = parseInt(li.text, 10); if (!isNaN(n) && n > last) last = n; });
  for (var p = 2; p <= last; p++) out = out.concat(items(get(url + "/chaptersList?page=" + p)));
  return out;
}

function pageList(chapterUrl) {
  var body = get(chapterUrl);
  if (body.indexOf("text-error-500-400-token") >= 0) throw new Error("Лицензировано - глава удалена по требованию правообладателя");
  return velvet.select(body, "img.page-image").map(img).filter(Boolean);
}

// A title link picked from a page ("import from this page"); returns the title's key or null.
function linkToUrl(href) {
  var m = /^https?:\/\/[^\/]+(\/manga\/[a-z0-9_-]+)\/?(?:[?#].*)?$/i.exec(href);
  return m ? m[1] : null;
}

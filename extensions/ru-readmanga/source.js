// ReadManga (Russian, GroupLe network). Every URL the app stores is a relative path, so the mirrors
// below are interchangeable: the first one that answers is used (a mirror that is blocked in your region,
// e.g. "https://1.readmanga.io", simply falls through to the next one). Put your own mirror first if needed.
var MIRRORS = ["https://a.zazaza.me", "https://1.readmanga.club", "https://readmanga.live", "https://1.readmanga.io"];
var BASE = MIRRORS[0];
var STEP = 50;
// 18+ GroupLe sister site (SeiManga: the same engine, JSON catalogue and reader). With "Show 18+ content" on its
// catalogue is merged into the lists; its titles and chapters carry the "/sei~" path prefix so later calls know
// which site to ask.
var ADULT_MIRRORS = ["https://1.seimanga.me"];
var SEI = "/sei~";
var PFX = "";

function adult() { return !!(velvet.settings && velvet.settings.adult === "1"); }

function abs(u) {
  if (!u) return null;
  if (u.indexOf("//") === 0) return "https:" + u;
  if (u.indexOf("http") === 0) return u;
  return BASE + (u.charAt(0) === "/" ? "" : "/") + u;
}
function path(u) { return u.replace(/^https?:\/\/[^\/]+/, ""); }
function host(u) { var m = /^https?:\/\/([^\/]+)/.exec(u || ""); return m ? m[1] : ""; }

// GET `p` (a path) from the first mirror that serves it. Returns the body and remembers the mirror in BASE.
function get(p, json) {
  var mirrors = MIRRORS;
  if (p.indexOf(SEI) === 0) { mirrors = ADULT_MIRRORS; p = p.substring(SEI.length); PFX = SEI; BASE = mirrors[0]; }
  var firstErr = null;
  for (var i = 0; i < mirrors.length; i++) {
    var res;
    try {
      res = velvet.fetch({ url: mirrors[i] + p, headers: json ? { "Accept": "application/json, text/plain, */*" } : {} });
    } catch (e) { firstErr = firstErr || e; continue; }
    // redirected to another site/mirror (domain change or a parking page): not usable
    if (host(res.url) && host(res.url) !== host(mirrors[i])) { firstErr = firstErr || new Error("ReadManga: " + mirrors[i] + " перенаправляет на " + res.url); continue; }
    // GroupLe answers some real pages (readers, adult titles before the "mtr" cookie is set) with HTTP 404
    // but a complete body, so judge by content, not just by status.
    var page404 = res.status === 404 && /item-row|chapter-link|rm_h\.reader|cr-hero/.test(res.body || "");
    if ((res.status === 200 && (json || res.body.indexOf("<html") >= 0 || res.body.indexOf("<!DOCTYPE") >= 0)) || page404) { BASE = mirrors[i]; return res.body; }
    var err = res.status === 404 ? new Error("Страница недоступна (404). Возможно, нужна авторизация на сайте")
      : new Error("ReadManga: HTTP " + res.status + " (" + mirrors[i] + ")");
    firstErr = firstErr || err;
  }
  throw firstErr || new Error("ReadManga: ни одно зеркало не отвечает");
}

function catalogAt(prefix, sort, query, page) {
  var url = prefix + "/api/catalog/search?offset=" + STEP * (page - 1) + "&sortType=" + sort +
    (query ? "&q=" + encodeURIComponent(query) : "");
  var j = JSON.parse(get(url, true));
  return {
    mangas: (j.list || []).map(function (m) {
      return { url: prefix + "/" + m.elementId.linkName, title: m.name, cover_url: m.picUrl || null };
    }),
    has_next: j.offset + j.limit < j.total
  };
}

function catalog(sort, query, page) {
  var r = catalogAt("", sort, query, page);
  if (adult()) {
    try {
      var x = catalogAt(SEI, sort, query, page), out = [];
      for (var i = 0; i < Math.max(r.mangas.length, x.mangas.length); i++) {
        if (i < r.mangas.length) out.push(r.mangas[i]);
        if (i < x.mangas.length) out.push(x.mangas[i]);
      }
      r = { mangas: out, has_next: r.has_next || x.has_next };
    } catch (e) { velvet.log("ReadManga: 18+ list not loaded: " + e); }
  }
  return r;
}

function popularManga(page) { return catalog("RATING", "", page); }
function latestUpdates(page) { return catalog("DATE_UPDATE", "", page); }
function searchManga(args) { return catalog("RATING", args.query, args.page); }

function one(body, sel) { return velvet.select(body, sel)[0]; }

function mangaDetails(url) {
  var body = get(url);
  var info = {};
  velvet.select(body, ".cr-hero .cr-info-details > *").forEach(function (el) {
    var t = one(el.html, ".cr-info-details-item__title"), v = one(el.html, ".cr-info-details-item__status");
    if (t && v && !info[t.text.toLowerCase()]) info[t.text.toLowerCase()] = v.text.toLowerCase();
  });
  var release = info["выпуск"] || "", translation = info["перевод"] || "";
  var authors = [], artists = [];
  velvet.select(body, ".cr-main-person-item").forEach(function (p) {
    var role = (one(p.html, ".cr-main-person-item__role") || { text: "" }).text.toLowerCase();
    var name = (one(p.html, ".cr-main-person-item__name") || { text: "" }).text;
    if (!name) return;
    if (/автор|сценар/.test(role)) authors.push(name);
    else if (/худож|иллюст/.test(role)) artists.push(name);
  });
  var genres = [];
  var cat = one(body, ".cr-hero-short-details a[href*='/list/category/']");
  var age = one(body, ".cr-hero-short-details a[href*='/list/limitation/']");
  if (cat) genres.push(cat.text);
  if (age) genres.push({ "NC-17": "18+", "R18+": "18+", R: "16+", G: "16+", PG: "16+", "PG-13": "12+" }[age.text] || age.text);
  velvet.select(body, ".creation-element-tags .creation-element-tags__item:not(.creation-element-tags__item--misc) span:not(.text-secondary)")
    .forEach(function (t) { genres.push(t.text); });
  var poster = one(body, ".cr-hero-poster__img") || one(body, ".cr-hero-overlay__bg");
  var title = one(body, ".cr-hero-names__main");
  var meta = one(body, "meta[itemprop=name]");
  var desc = one(body, "div[itemprop=description].content-reset");
  var alts = velvet.select(body, "#alt-names-dialog .modal-body .py-1").map(function (a) { return a.text; }).filter(Boolean);
  var d = (desc ? desc.text : "") + (alts.length ? "\n\nАльтернативные названия:\n" + alts.join(" / ") : "");
  var status = "unknown";
  if (/продолж|начат/.test(release)) status = "ongoing";
  else if (/заверш/.test(release)) status = "completed";
  else if (/приост|заморож/.test(release)) status = "hiatus";
  return {
    url: url,
    title: title ? title.text : (meta ? meta.attrs.content : ""),
    cover_url: poster ? abs(poster.attrs.src || poster.attrs["data-src"] || poster.attrs["data-original"] || poster.attrs["data-bg"]) : null,
    author: authors.filter(function (x, i, a) { return a.indexOf(x) === i; }).join(", ") || null,
    artist: artists.filter(function (x, i, a) { return a.indexOf(x) === i; }).join(", ") || null,
    description: d.trim() || null,
    genres: genres.filter(Boolean),
    status: status
  };
}

function ruDate(s) {
  var m = (s || "").match(/(\d{1,2})\.(\d{1,2})\.(\d{2,4})/);
  if (!m) return 0;
  var y = +m[3]; if (y < 100) y += 2000;
  return Date.UTC(y, +m[2] - 1, +m[1]);
}

function chapterList(url) {
  var body = get(url);
  url = url.indexOf(SEI) === 0 ? url.substring(SEI.length) : url;
  if (body.indexOf("Запрещена публикация произведения по копирайту") >= 0) throw new Error("Лицензировано - главы удалены по требованию правообладателя");
  var hash = body.match(/user_hash.+'(.+)'/);
  var qs = hash ? "?d=" + hash[1] + "&mtr=true" : "?mtr=true";
  var out = [];
  velvet.select(body, "tr.item-row").forEach(function (row) {
    var link = one(row.html, "a.chapter-link");
    var title = one(row.html, "td.item-title");
    var dateCell = one(row.html, "td.date:not(.text-info)");
    if (!link || !title || !dateCell) return;
    var num = parseFloat(title.attrs["data-num"]) / 10;
    var dates = velvet.select(row.html, "td.d-none");
    out.push({
      url: PFX + path(link.attrs.href) + qs,
      name: link.text,
      number: isNaN(num) ? -1 : num,
      scanlator: scanlators(link.attrs.title),
      date_upload: ruDate(dates.length ? dates[dates.length - 1].text : dateCell.text)
    });
  });
  if (!out.length) out = fallbackChapters(body, url, qs);
  return out;
}

function scanlators(title) {
  return (title || "").split(/\s*\(?Переводчик\)?\s*(?:,|$)/).map(function (s) { return s.trim(); }).filter(Boolean).join(", ") || null;
}

// Layout-independent fallback (some mirrors serve a different table markup): every link that looks like
// "/<title>/vol<N>/<chapter>" belongs to the chapter list.
function fallbackChapters(body, url, qs) {
  var slug = url.replace(/^\/+/, "").split(/[\/?#]/)[0];
  var re = new RegExp("^(?:https?:\\/\\/[^\\/]+)?\\/" + slug.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") + "\\/(vol\\d+\\/[\\d.]+|ch[\\d.]+)(?:\\?.*)?$");
  var seen = {}, out = [];
  var anchors = velvet.select(body, "table a, .chapters a, #chapters-list a");
  if (!anchors.length) anchors = velvet.select(body, "a");
  anchors.forEach(function (a) {
    var href = a.attrs.href || "";
    var m = re.exec(href);
    if (!m || /^\s*(Читать|Продолжить)/i.test((a.text || "") + " " + (a.attrs.title || ""))) return;
    var p = path(href).split("?")[0];
    if (seen[p]) return;
    seen[p] = true;
    var n = /([\d.]+)$/.exec(m[1]);
    var row = a.html;
    out.push({
      url: PFX + p + qs,
      name: (a.text || "").trim() || p.split("/").slice(-2).join(" / "),
      number: n ? parseFloat(n[1]) : -1,
      scanlator: scanlators(a.attrs.title),
      date_upload: ruDate(row)
    });
  });
  return out;
}

function pageList(chapterUrl) {
  var body = get(chapterUrl);
  if (velvet.select(body, "form.purchase-form").length || velvet.select(body, "div.alert").length) {
    throw new Error("Эта глава платная или требует авторизации. Используйте сайт");
  }
  var script = velvet.select(body, "script").filter(function (s) { return s.html.indexOf("chapterInfo") >= 0; })[0];
  if (!script) throw new Error("Дизайн сайта изменился - требуется обновление расширения");
  var code = script.html;
  var mark = code.indexOf("rm_h.readerInit(") >= 0 ? "rm_h.readerInit(" : code.indexOf("rm_h.readerDoInit(") >= 0 ? "rm_h.readerDoInit(" : null;
  if (!mark) throw new Error("Дизайн сайта изменился - требуется обновление расширения");
  var begin = code.indexOf(mark);
  var args = code.substring(begin, code.indexOf(");", begin));
  var re = /\[['"](.*?)['"],['"](.*?)['"],['"](.*?)['"].*?\]/g, m, pages = [];
  while ((m = re.exec(args)) !== null) {
    var host = m[1], middle = m[2], end = m[3], u;
    if (!middle && end.indexOf("/static/") === 0) u = BASE + end;
    else if (/\/manga\/$/.test(middle)) u = host + end;
    else u = middle + host + end;
    if (u.indexOf("://") < 0) u = "https:" + u;
    if (u.indexOf("one-way.work") >= 0) u = u.split("?")[0];
    pages.push(u.replace("//resh", "//h"));
  }
  return pages;
}

// A title link picked from a page ("import from this page"); returns the title's key or null.
var NOT_TITLES = /^\/(list|search|internal|private|user|users|forum|news|auth|login|register|registration|about|support|person|author|static|info|recommendations|top|random|collections?|tags?|genres?)$/i;
function linkToUrl(href) {
  var m = /^https?:\/\/([^\/]+)(\/[a-z0-9_]+(?:__[a-z0-9]+)?)\/?(?:[?#].*)?$/i.exec(href);
  if (!m || NOT_TITLES.test(m[2]) || m[2].length < 4) return null;
  return (/seimanga/.test(m[1]) ? SEI : "") + m[2];
}

// ReadManga (Russian, GroupLe network). Change BASE if the mirror is blocked in your region
// (e.g. "https://1.readmanga.io"); the site structure is the same.
var BASE = "https://a.zazaza.me";
var STEP = 50;

function abs(u) {
  if (!u) return null;
  if (u.indexOf("//") === 0) return "https:" + u;
  if (u.indexOf("http") === 0) return u;
  return BASE + (u.charAt(0) === "/" ? "" : "/") + u;
}
function path(u) { return u.replace(/^https?:\/\/[^\/]+/, ""); }

function get(url, json) {
  var res = velvet.fetch({ url: url, headers: json ? { "Accept": "application/json, text/plain, */*" } : {} });
  if (res.status === 404) throw new Error("Страница недоступна (404). Возможно, нужна авторизация на сайте");
  if (res.status >= 400) throw new Error("ReadManga: HTTP " + res.status);
  if (res.url && res.url.indexOf(BASE) !== 0) throw new Error("ReadManga: перенаправление на " + res.url + " - смените домен (BASE)");
  return res.body;
}

function catalog(sort, query, page) {
  var url = BASE + "/api/catalog/search?offset=" + STEP * (page - 1) + "&sortType=" + sort +
    (query ? "&q=" + encodeURIComponent(query) : "");
  var j = JSON.parse(get(url, true));
  return {
    mangas: (j.list || []).map(function (m) {
      return { url: "/" + m.elementId.linkName, title: m.name, cover_url: m.picUrl || null };
    }),
    has_next: j.offset + j.limit < j.total
  };
}

function popularManga(page) { return catalog("RATING", "", page); }
function latestUpdates(page) { return catalog("DATE_UPDATE", "", page); }
function searchManga(args) { return catalog("RATING", args.query, args.page); }

function one(body, sel) { return velvet.select(body, sel)[0]; }

function mangaDetails(url) {
  var body = get(BASE + url);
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
  var body = get(BASE + url);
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
      url: path(link.attrs.href) + qs,
      name: link.text,
      number: isNaN(num) ? -1 : num,
      scanlator: (link.attrs.title || "").split(/\s*\(?Переводчик\)?\s*(?:,|$)/).map(function (s) { return s.trim(); }).filter(Boolean).join(", ") || null,
      date_upload: ruDate(dates.length ? dates[dates.length - 1].text : dateCell.text)
    });
  });
  return out;
}

function pageList(chapterUrl) {
  var body = get(BASE + chapterUrl);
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

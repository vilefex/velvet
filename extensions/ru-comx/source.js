// COM-X (Russian comics) - DLE engine. If the site shows its "guard" challenge, open it once in a browser.
var BASE = "https://com-x.life";

function abs(u) {
  if (!u) return null;
  if (u.indexOf("//") === 0) return "https:" + u;
  if (u.indexOf("http") === 0) return u;
  return BASE + (u.charAt(0) === "/" ? "" : "/") + u;
}
function path(u) { return u.replace(/^https?:\/\/[^\/]+/, ""); }
function img(n) { return abs(n.attrs["data-src"] || n.attrs.src); }

function request(url, form) {
  var req = { url: url };
  if (form) {
    req.method = "POST";
    req.headers = { "Content-Type": "application/x-www-form-urlencoded" };
    req.body = Object.keys(form).map(function (k) { return k + "=" + encodeURIComponent(form[k]); }).join("&");
  }
  var res = velvet.fetch(req);
  if (/^https?:\/\/[^\/]+\/_c(\/|$)/.test(res.url || "")) throw new Error("COM-X: защита сайта (DLE guard). Откройте сайт в браузере и повторите");
  if (res.status === 403) throw new Error("Контент недоступен (403). Возможно, нужна авторизация");
  if (res.status >= 400) throw new Error("COM-X: HTTP " + res.status);
  return res.body;
}

function localTitle(t) { return t.replace(" / ", " | ").split(" | ").pop().trim(); }

function parseList(body, page) {
  var mangas = velvet.select(body, "#dle-content > .readed").map(function (c) {
    var a = velvet.select(c.html, ".readed__title > a")[0];
    if (!a) return null;
    var im = velvet.select(c.html, "img")[0];
    return { url: path(a.attrs.href), title: localTitle(a.text), cover_url: im ? img(im) : null };
  }).filter(Boolean);
  var next = velvet.select(body, "div.pagination__pages a").some(function (a) {
    return (a.attrs.href || "").indexOf("/page/" + (page + 1) + "/") >= 0;
  });
  return { mangas: mangas, has_next: next };
}

function catalog(sortBy, page) {
  var url = BASE + "/comix-read/" + (page > 1 ? "page/" + page + "/" : "");
  return parseList(request(url, { dlenewssortby: sortBy, dledirection: "desc",
    set_new_sort: "dle_sort_cat_1", set_direction_sort: "dle_direction_cat_1" }), page);
}

function popularManga(page) { return catalog("rating", page); }
function latestUpdates(page) { return catalog("editdate", page); }
function searchManga(args) {
  return parseList(request(BASE + "/search/" + encodeURIComponent(args.query) + "/page/" + args.page + "/"), args.page);
}

function listItem(body, label) {
  var li = velvet.select(body, ".page__list > li").filter(function (l) {
    var d = velvet.select(l.html, "div")[0];
    return d && d.text.indexOf(label) >= 0;
  })[0];
  if (!li) return null;
  var a = velvet.select(li.html, "a")[0];
  if (a && a.text) return a.text;
  var d = velvet.select(li.html, "div")[0];
  var t = li.text.replace(d.text, "").trim();
  return t || null;
}

function mangaDetails(url) {
  var body = request(BASE + url);
  var h1 = velvet.select(body, "header.page__header h1")[0];
  var poster = velvet.select(body, "div.page__poster img")[0];
  var desc = velvet.select(body, "div.page__text")[0];
  var orig = velvet.select(body, ".page__title-original")[0];
  var crumbs = velvet.select(body, ".speedbar a");
  var cat = (crumbs.length ? crumbs[crumbs.length - 1].text : "").toLowerCase();
  var genres = [{ manga: "Манга", manhwa: "Манхва", manhua: "Маньхуа" }[cat] || "Комикс"];
  velvet.select(body, "div.page__tags a").forEach(function (a) { genres.push(a.text); });
  var s = (listItem(body, "Статус") || "").toLowerCase();
  var status = "unknown";
  if (s.indexOf("перевод продолжается") >= 0) status = "ongoing";
  else if (s.indexOf("продолжается") >= 0 || s.indexOf(" из ") >= 0 || s.indexOf("онгоинг") >= 0) status = "ongoing";
  else if (/заверш|лимитка|ван шот|графический роман/.test(s)) status = "completed";
  else if (/заморожен|приостановлен/.test(s)) status = "hiatus";
  var year = listItem(body, "Год"), pub = listItem(body, "Издатель");
  var d = [[year, pub].filter(Boolean).join(" · "), desc ? desc.text : "", orig ? "Оригинальное название: " + orig.text : ""].filter(Boolean).join("\n\n");
  return {
    url: url,
    title: h1 ? h1.text : "",
    cover_url: poster ? img(poster) : null,
    author: listItem(body, "Автор"),
    artist: listItem(body, "Художник"),
    description: d || null,
    genres: genres,
    status: status
  };
}

// window.__DATA__ = {...}; embedded in a <script>
function pageData(body, untilNextWindow) {
  var scripts = velvet.select(body, "script").filter(function (s) { return s.html.indexOf("window.__DATA__") >= 0; });
  if (!scripts.length) throw new Error("COM-X: не найдены данные страницы");
  var src = scripts[0].html;
  var json = src.substring(src.indexOf("window.__DATA__ = ") + "window.__DATA__ = ".length);
  if (untilNextWindow) json = json.split("window.")[0];
  json = json.substring(0, json.lastIndexOf(";")).trim();
  return JSON.parse(json);
}

function decode(s) {
  return s.replace(/&quot;/g, '"').replace(/&#039;|&#39;/g, "'").replace(/&amp;/g, "&").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/\s{2,}/g, " ").trim();
}

function parseDate(s) {
  var m = (s || "").match(/(\d{1,2})\.(\d{1,2})\.(\d{4})/);
  return m ? Date.UTC(+m[3], +m[2] - 1, +m[1]) : 0;
}

function chapterList(url) {
  var body = request(BASE + url);
  if (body.indexOf("не имеют доступа") >= 0) throw new Error("Авторизуйтесь для просмотра контента");
  var data = pageData(body, false);
  return (data.chapters || []).map(function (c) {
    return { url: "/reader/" + data.news_id + "/" + c.id, name: decode(c.title), number: c.number || -1, date_upload: parseDate(c.date) };
  });
}

function pageList(chapterUrl) {
  var body = request(BASE + chapterUrl);
  if (body.indexOf("Выпуск был удален по требованию правообладателя") >= 0) throw new Error("Лицензировано");
  var data = pageData(body, true);
  var host = data.host;
  return (data.images || []).map(function (f) { return "https://" + host + "/comix/" + f; });
}

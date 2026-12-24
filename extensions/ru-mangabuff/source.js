// MangaBuff (Russian) - HTML scraping.
var BASE = "https://mangabuff.ru";

function abs(u) {
  if (!u) return null;
  if (u.indexOf("//") === 0) return "https:" + u;
  if (u.indexOf("http") === 0) return u;
  return BASE + (u.charAt(0) === "/" ? "" : "/") + u;
}
function path(u) { return u.replace(/^https?:\/\/[^\/]+/, ""); }

function adult() { return !!(velvet.settings && velvet.settings.adult === "1"); }
function loginError(msg) { return new Error("MangaBuff: " + msg + " [[verify:" + BASE + "/login]]"); }

function verifyError(msg) { return new Error("MangaBuff: " + msg + " [[verify:" + BASE + "/]]"); }

function guarded(res) {
  var b = res.body || "";
  return /ddos-guard|__ddg|cf-chl|Just a moment|Checking your browser/i.test(b.substring(0, 4000)) && b.indexOf("cards__item") < 0 && b.indexOf("chapters__item") < 0;
}

// 18+ titles answer guests with a stub page ("Доступ ограничен 18+ ... только авторизованные пользователи")
// or with a bare HTTP 404: both mean "sign in", not "the title is gone".
function adultGate(res) {
  var b = res.body || "";
  if (b.indexOf("cards__item") >= 0 || b.indexOf("chapters__item") >= 0 || b.indexOf("reader__pages") >= 0) return false;
  return /Доступ ограничен 18\+|только авторизованные пользователи/i.test(b);
}

function get(url, referer) {
  var res = velvet.fetch(referer ? { url: url, headers: { "Referer": referer } } : url);
  var geo = (res.body || "").indexOf("restricted access from your current IP") >= 0;
  if (geo) throw new Error("MangaBuff: доступ с вашего IP закрыт (гео-блокировка DDoS-Guard). Нужен российский IP/VPN");
  if (res.status === 401) {
    // Guests get 401 from the reader. Warm the session up (cookies + CSRF) and retry once with a Referer;
    // if the site still refuses, the chapter needs an account (adult / restricted titles).
    try { velvet.fetch(BASE + "/"); } catch (e) { /* retry anyway */ }
    res = velvet.fetch({ url: url, headers: { "Referer": referer || BASE + "/" } });
    if (res.status === 401) throw loginError("для этой главы нужна авторизация (HTTP 401). Войдите в аккаунт в браузере и нажмите Done");
  }
  if (res.status === 403 || res.status === 503 || guarded(res)) throw verifyError("сайт требует проверку браузера (DDoS-Guard)");
  if (adultGate(res)) throw loginError("контент 18+ доступен только авторизованным пользователям. Войдите в аккаунт в браузере и нажмите Done");
  if (res.status === 404) {
    // Guests get a bare 404 for adult titles/chapters. Offer the browser login; a title that was really removed
    // simply stays unavailable after signing in.
    throw loginError("страница недоступна (404) - тайтл 18+ или удалён. Войдите в аккаунт в браузере и нажмите Done");
  }
  if (res.status >= 400) throw new Error("MangaBuff: HTTP " + res.status);
  return res;
}

// velvet.select() returns the INNER html of a node. A card is itself a link (<a class="cards__item">),
// so looking for an <a> inside it finds nothing: use the node's own attributes first.
function linkOf(c) {
  if (c.attrs && c.attrs.href) return c;
  return velvet.select(c.html, "a")[0] || null;
}

function cards(body) {
  var mangas = velvet.select(body, ".cards .cards__item, .cards a[href^='/manga/']").map(function (c) {
    var a = linkOf(c);
    if (!a || !a.attrs.href) return null;
    var nameNode = velvet.select(c.html, ".cards__name")[0];
    var im = velvet.select(c.html, "img")[0];
    var name = (nameNode && nameNode.text) || (a.attrs.title || "").trim() || (im && im.attrs.alt) || "";
    if (!name) return null;
    var p = path(a.attrs.href);
    var slug = p.replace(/[?#].*$/, "").replace(/\/+$/, "").split("/").pop();
    return { url: p, title: name.trim(), cover_url: BASE + "/img/manga/posters/" + slug + ".jpg" };
  }).filter(Boolean);
  var seen = {};
  mangas = mangas.filter(function (m) { if (seen[m.url]) return false; seen[m.url] = true; return true; });
  // A 200 page without any card list is an anti-bot interstitial, not an empty catalogue.
  if (!mangas.length && velvet.select(body, ".cards").length === 0 && !/Ничего не найдено|не найдено/i.test(body)) {
    throw verifyError("каталог не получен (страница-заглушка антибота)");
  }
  var next = velvet.select(body, ".pagination .pagination__button a").some(function (a) { return a.text.indexOf("Вперёд") >= 0; });
  return { mangas: mangas, has_next: next };
}

function catalog(sort, page) {
  var base = BASE + "/manga?sort=" + sort + (page > 1 ? "&page=" + page : "");
  var r = cards(get(base).body);
  if (adult()) {
    // 18+ titles are only listed through the age filter: add that list to the regular one
    try {
      var x = cards(get(base + "&age_rating%5B%5D=18%2B").body);
      var seen = {};
      r.mangas.forEach(function (m) { seen[m.url] = true; });
      x.mangas.forEach(function (m) { if (!seen[m.url]) r.mangas.push(m); });
      r.has_next = r.has_next || x.has_next;
    } catch (e) { velvet.log("MangaBuff: 18+ list not loaded: " + e); }
  }
  return r;
}

function popularManga(page) { return catalog("real_views", page); }
function latestUpdates(page) { return catalog("updated_at", page); }
function searchManga(args) {
  if (args.query.length < 3) throw new Error("Запрос должен содержать не менее 3 символов");
  return cards(get(BASE + "/search?type=manga&q=" + encodeURIComponent(args.query) + (args.page > 1 ? "&page=" + args.page : "")).body);
}

function firstText(body, sel) { var n = velvet.select(body, sel)[0]; return n ? n.text : null; }

function mangaDetails(url) {
  var body = get(BASE + url).body;
  var desc = [];
  var d = firstText(body, ".manga__description"); if (d) desc.push(d);
  var views = firstText(body, ".manga__views"); if (views) desc.push("Просмотров: " + views);
  var alts = velvet.select(body, ".manga__name-alt > span, .manga-mobile__name-alt > span").map(function (s) { return s.text; });
  if (alts.length) desc.push("Альтернативные названия:\n" + alts.map(function (a) { return "• " + a; }).join("\n"));
  var links = velvet.select(body, ".manga__middle-links > a, .manga-mobile__info > a");
  var genres = links.slice(0, Math.max(links.length - 1, 0)).map(function (a) { return a.text; });
  velvet.select(body, ".tags > .tags__item").forEach(function (t) { genres.push(t.text); });
  var st = links.length ? links[links.length - 1].text.toLowerCase() : "";
  var status = { "завершен": "completed", "продолжается": "ongoing", "заморожен": "hiatus", "заброшен": "cancelled" }[st] || "unknown";
  var img = velvet.select(body, ".manga__img img, img.manga-mobile__image")[0];
  return {
    url: url,
    title: firstText(body, "h1, .manga__name, .manga-mobile__name") || "",
    cover_url: img ? abs(img.attrs.src) : null,
    description: desc.join("\n\n") || null,
    genres: genres,
    status: status
  };
}

function ruDate(s) {
  var m = (s || "").match(/(\d{1,2})\.(\d{1,2})\.(\d{4})/);
  return m ? Date.UTC(+m[3], +m[2] - 1, +m[1]) : 0;
}

function chapterNodes(html) {
  return velvet.select(html, "a.chapters__item").map(function (a) {
    var parts = velvet.select(a.html, ".chapters__volume, .chapters__value, .chapters__name").map(function (x) { return x.text; });
    var val = velvet.select(a.html, ".chapters__value")[0];
    var n = val ? parseFloat(val.text.replace(/^\S+\s+/, "")) : NaN;
    var date = velvet.select(a.html, ".chapters__add-date")[0];
    return { url: path(a.attrs.href), name: parts.join(" "), number: isNaN(n) ? -1 : n, date_upload: date ? ruDate(date.text) : 0 };
  });
}

function loadOlder(res, url) {
  var id = velvet.select(res.body, ".manga")[0].attrs["data-id"];
  var token = velvet.select(res.body, "meta[name='csrf-token']")[0].attrs.content;
  function post(tok) {
    return velvet.fetch({ url: BASE + "/chapters/load", method: "POST", headers: {
      "Content-Type": "application/x-www-form-urlencoded; charset=UTF-8", "X-CSRF-TOKEN": tok,
      "X-Requested-With": "XMLHttpRequest", "Accept": "application/json", "Referer": BASE + url },
      body: "manga_id=" + encodeURIComponent(id) });
  }
  var more = post(token);
  if (more.status >= 400) { // stale CSRF token / session: take a fresh one from the home page and retry
    var fresh = velvet.select(velvet.fetch(BASE + "/").body, "meta[name='csrf-token']")[0];
    if (fresh) more = post(fresh.attrs.content);
  }
  if (more.status >= 400) throw new Error("HTTP " + more.status);
  return chapterNodes(JSON.parse(more.body).content);
}

function chapterList(url) {
  var res = get(BASE + url);
  var out = chapterNodes(res.body);
  // The page only embeds the newest 100 chapters; the rest is loaded via a CSRF-protected POST.
  if (velvet.select(res.body, ".load-chapters-trigger").length) {
    try { out = out.concat(loadOlder(res, url)); } catch (e) { velvet.log("MangaBuff: older chapters not loaded: " + e); }
  }
  var seenUrl = {};
  out = out.filter(function (c) { if (seenUrl[c.url]) return false; seenUrl[c.url] = true; return true; });
  return out;
}

function pageList(chapterUrl) {
  var body = get(BASE + chapterUrl, BASE + chapterUrl.replace(/\/[^\/]+\/[^\/]+\/?$/, "")).body;
  return velvet.select(body, ".reader__pages img").map(function (i) {
    return abs(i.attrs["data-src"] || i.attrs.src);
  }).filter(Boolean);
}

// A title link picked from a page ("import from this page"); returns the title's key or null.
function linkToUrl(href) {
  var m = /^https?:\/\/[^\/]+(\/manga\/[a-z0-9_-]+)\/?(?:[?#].*)?$/i.exec(href);
  return m ? m[1] : null;
}

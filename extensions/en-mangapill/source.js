// MangaPill (English) - plain HTML scraping.
var BASE = "https://mangapill.com";

function abs(u) {
  if (!u) return null;
  if (u.indexOf("//") === 0) return "https:" + u;
  if (u.indexOf("http") === 0) return u;
  return BASE + (u.charAt(0) === "/" ? "" : "/") + u;
}

function html(url) {
  var res = velvet.fetch(url);
  if (res.status >= 400) throw new Error("MangaPill: HTTP " + res.status);
  return res.body;
}

// Cards look like: <div><a href="/manga/ID/slug"><figure><img data-src></figure></a>... .line-clamp-2 title ...</div>
function cardsFrom(body, selector) {
  var seen = {}, out = [];
  velvet.select(body, selector).forEach(function (card) {
    var link = velvet.select(card.html, "a[href^='/manga/']")[0];
    if (!link) return;
    var url = link.attrs.href;
    if (seen[url]) return;
    var titleNode = velvet.select(card.html, ".line-clamp-2")[0];
    var img = velvet.select(card.html, "img")[0];
    var title = titleNode ? titleNode.text : link.text;
    if (!title) return;
    seen[url] = true;
    out.push({
      url: url,
      title: title,
      cover_url: img ? abs(img.attrs["data-src"] || img.attrs.src) : null
    });
  });
  return out;
}

function popularManga(page) {
  // The site has no popularity listing; "Trending Mangas" on the home page is the closest.
  var mangas = cardsFrom(html(BASE + "/"), ".grid.justify-end > div:not([class])");
  return { mangas: page > 1 ? [] : mangas, has_next: false };
}

function latestUpdates(page) {
  var mangas = cardsFrom(html(BASE + "/chapters"), ".grid > div:not([class])");
  return { mangas: page > 1 ? [] : mangas, has_next: false };
}

function searchManga(args) {
  var body = html(BASE + "/search?q=" + encodeURIComponent(args.query) + "&page=" + args.page);
  var mangas = cardsFrom(body, ".grid > div:not([class])");
  var next = velvet.select(body, "a.btn.btn-sm").filter(function (a) { return /next/i.test(a.text); });
  return { mangas: mangas, has_next: next.length > 0 };
}

function mangaDetails(url) {
  var body = html(abs(url));
  var h1 = velvet.select(body, "h1")[0];
  var img = velvet.select(body, "img[data-src]")[0];
  var desc = velvet.select(body, "div.container p").filter(function (p) {
    return p.text.length > 40 && !/Due to recent updates|discontinue supporting/i.test(p.text);
  })[0];
  var genres = velvet.select(body, "a[href*='genre']").map(function (a) { return a.text; });
  var info = velvet.select(body, "div.container div").map(function (d) { return d.text; })
    .filter(function (t) { return /^Type /.test(t) && /Status /.test(t); })[0] || "";
  var status = "unknown";
  if (/Status\s+publishing/i.test(info)) status = "ongoing";
  else if (/Status\s+finished/i.test(info)) status = "completed";
  else if (/Status\s+on hiatus/i.test(info)) status = "hiatus";
  else if (/Status\s+discontinued/i.test(info)) status = "cancelled";
  return {
    url: url,
    title: h1 ? h1.text : "",
    cover_url: img ? abs(img.attrs["data-src"]) : null,
    description: desc ? desc.text : null,
    genres: genres,
    status: status
  };
}

function chapterList(url) {
  var body = html(abs(url));
  return velvet.select(body, "#chapters a[href^='/chapters/']").map(function (a) {
    var m = a.text.match(/(\d+(?:\.\d+)?)\s*$/);
    return { url: a.attrs.href, name: a.text, number: m ? parseFloat(m[1]) : -1, date_upload: 0 };
  });
}

function pageList(chapterUrl) {
  var body = html(abs(chapterUrl));
  return velvet.select(body, "picture img").map(function (img) {
    return abs(img.attrs["data-src"] || img.attrs.src);
  }).filter(Boolean);
}

// A title link picked from a page ("import from this page"); returns the title's key or null.
function linkToUrl(href) {
  var m = /^https?:\/\/[^\/]+(\/manga\/\d+\/[^\/?#]+)\/?(?:[?#].*)?$/i.exec(href);
  return m ? m[1] : null;
}

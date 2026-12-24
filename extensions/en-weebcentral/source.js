// Weeb Central (English) - HTML fragments served by the site's HTMX endpoints.
var BASE = "https://weebcentral.com";
var LIMIT = 32; // the endpoint always returns 32 entries

function html(url) {
  var res = velvet.fetch(url);
  if (res.status >= 400) throw new Error("Weeb Central: HTTP " + res.status);
  return res.body;
}

function clean(title) { return title.replace(/\s*\([^)]*\)\s*$/, "").trim() || title; }

function catalog(sort, query, page) {
  var url = BASE + "/search/data?text=" + encodeURIComponent((query || "").replace(/[!#:()]/g, " ").trim()) +
    "&sort=" + encodeURIComponent(sort) + "&order=Descending&official=Any&anime=Any&adult=Any" +
    "&display_mode=Full%20Display&limit=" + LIMIT + "&offset=" + ((page - 1) * LIMIT);
  var body = html(url);
  var seen = {};
  var mangas = [];
  velvet.select(body, "article > section > a").forEach(function (a) {
    var href = a.attrs.href;
    if (!href || seen[href]) return;
    seen[href] = true;
    var img = velvet.select(a.html, "img")[0];
    var title = img && img.attrs.alt ? img.attrs.alt.replace(/\s+cover$/i, "") : a.text;
    mangas.push({ url: href, title: clean(title), cover_url: img ? img.attrs.src : null });
  });
  return { mangas: mangas, has_next: velvet.select(body, "button").length > 0 };
}

function popularManga(page) { return catalog("Popularity", "", page); }
function latestUpdates(page) { return catalog("Latest Updates", "", page); }
function searchManga(args) { return catalog("Best Match", args.query, args.page); }

function liByLabel(body, label) {
  return velvet.select(body, "li").filter(function (li) {
    var s = velvet.select(li.html, "strong")[0];
    return s && s.text.indexOf(label) === 0;
  });
}

function mangaDetails(url) {
  var body = html(url);
  var title = velvet.select(body, "h1")[0];
  var cover = velvet.select(body, "section[x-data] picture img")[0];
  var authors = liByLabel(body, "Author").map(function (li) {
    return velvet.select(li.html, "a").map(function (a) { return a.text; }).join(", ");
  })[0];
  var genres = [];
  liByLabel(body, "Tag").concat(liByLabel(body, "Type")).forEach(function (li) {
    velvet.select(li.html, "a").forEach(function (a) { genres.push(a.text); });
  });
  var st = liByLabel(body, "Status")[0];
  var stText = st ? velvet.select(st.html, "a")[0] : null;
  var statusMap = { ongoing: "ongoing", complete: "completed", hiatus: "hiatus", canceled: "cancelled" };
  var d = liByLabel(body, "Description")[0];
  var p = d ? velvet.select(d.html, "p")[0] : null;
  return {
    url: url,
    title: title ? clean(title.text) : "",
    cover_url: cover ? cover.attrs.src : null,
    author: authors || null,
    description: p ? p.text : null,
    genres: genres,
    status: stText ? (statusMap[stText.text.toLowerCase()] || "unknown") : "unknown"
  };
}

function chapterList(url) {
  // /series/{id}/{slug} -> /series/{id}/full-chapter-list
  var m = url.match(/\/series\/([^\/?#]+)/);
  var body = html(BASE + "/series/" + m[1] + "/full-chapter-list");
  return velvet.select(body, "div[x-data] > a").map(function (a) {
    var name = velvet.select(a.html, "span.flex > span")[0];
    var time = velvet.select(a.html, "time[datetime]")[0];
    var official = velvet.select(a.html, "img").some(function (i) { return /official/i.test(i.attrs.src || ""); });
    var text = name ? name.text : a.text;
    var num = text.match(/(\d+(?:\.\d+)?)\s*$/);
    return {
      url: a.attrs.href.charAt(0) === "/" ? BASE + a.attrs.href : a.attrs.href,
      name: text,
      number: num ? parseFloat(num[1]) : -1,
      scanlator: official ? "Official" : null,
      date_upload: time ? (Date.parse(time.attrs.datetime) || 0) : 0
    };
  });
}

function pageList(chapterUrl) {
  var body = html(chapterUrl.replace(/[?#].*$/, "") + "/images?is_prev=False&reading_style=long_strip");
  return velvet.select(body, "section[x-data~='scroll'] > img, section > img").map(function (i) {
    return i.attrs.src;
  }).filter(Boolean);
}

// A title link picked from a page ("import from this page"); returns the title's key or null.
function linkToUrl(href) {
  var m = /^https?:\/\/[^\/]+\/series\/([A-Z0-9]+(?:\/[^\/?#]+)?)\/?(?:[?#].*)?$/i.exec(href);
  return m ? BASE + "/series/" + m[1] : null;
}

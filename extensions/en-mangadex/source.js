// MangaDex (English) - official public JSON API, https://api.mangadex.org/docs/
var API = "https://api.mangadex.org";
var COVERS = "https://uploads.mangadex.org/covers";
var LANG = "en";
var PAGE = 20;
function adult() { return !!(velvet.settings && velvet.settings.adult === "1"); }
// "pornographic" is only requested with the 18+ switch on
function ratings() {
  return "&contentRating[]=safe&contentRating[]=suggestive&contentRating[]=erotica" + (adult() ? "&contentRating[]=pornographic" : "");
}

function getJson(url) {
  // MangaDex rejects browser User-Agents on the API, so identify as a plain client.
  var res = velvet.fetch({ url: url, headers: { "Accept": "application/json", "User-Agent": "Velvet/0.1 (+https://github.com/vilefex/velvet)" } });
  if (res.status >= 400) throw new Error("MangaDex: HTTP " + res.status);
  return JSON.parse(res.body);
}

function pickTitle(attrs) {
  var t = attrs.title || {};
  if (t.en) return t.en;
  var keys = Object.keys(t);
  if (keys.length) return t[keys[0]];
  var alts = attrs.altTitles || [];
  for (var i = 0; i < alts.length; i++) { if (alts[i].en) return alts[i].en; }
  return "Untitled";
}

function rel(m, type) {
  return (m.relationships || []).filter(function (r) { return r.type === type; });
}

function toManga(m) {
  var cover = rel(m, "cover_art")[0];
  var file = cover && cover.attributes && cover.attributes.fileName;
  return {
    url: m.id,
    title: pickTitle(m.attributes),
    cover_url: file ? COVERS + "/" + m.id + "/" + file + ".512.jpg" : null
  };
}

function listing(query, page) {
  var offset = (page - 1) * PAGE;
  var url = API + "/manga?limit=" + PAGE + "&offset=" + offset +
    "&includes[]=cover_art&hasAvailableChapters=true&availableTranslatedLanguage[]=" + LANG +
    ratings() + query;
  var j = getJson(url);
  return { mangas: (j.data || []).map(toManga), has_next: offset + PAGE < (j.total || 0) };
}

function popularManga(page) { return listing("&order[followedCount]=desc", page); }
function latestUpdates(page) { return listing("&order[latestUploadedChapter]=desc", page); }
function searchManga(args) {
  return listing("&title=" + encodeURIComponent(args.query) + "&order[relevance]=desc", args.page);
}

function mangaDetails(id) {
  var j = getJson(API + "/manga/" + id + "?includes[]=cover_art&includes[]=author&includes[]=artist");
  var m = j.data, a = m.attributes;
  var names = function (type) {
    return rel(m, type).map(function (r) { return r.attributes && r.attributes.name; })
      .filter(Boolean).join(", ") || null;
  };
  var status = { ongoing: "ongoing", completed: "completed", hiatus: "hiatus", cancelled: "cancelled" }[a.status] || "unknown";
  var base = toManga(m);
  base.author = names("author");
  base.artist = names("artist");
  base.description = (a.description && (a.description.en || a.description[Object.keys(a.description)[0]])) || null;
  base.genres = (a.tags || []).map(function (t) { return t.attributes.name.en; }).filter(Boolean);
  base.status = status;
  return base;
}

function chapterList(id) {
  var out = [];
  var seen = {}; // one chapter per (volume, number): the rest are other groups' translations
  var offset = 0, limit = 500, total = 1;
  while (offset < total && offset < 10000) {
    var j = getJson(API + "/manga/" + id + "/feed?limit=" + limit + "&offset=" + offset +
      "&translatedLanguage[]=" + LANG + "&includes[]=scanlation_group" + ratings() +
      "&order[volume]=desc&order[chapter]=desc&order[publishAt]=desc");
    total = j.total || 0;
    (j.data || []).forEach(function (c) {
      var a = c.attributes;
      if (a.externalUrl || a.pages === 0) return; // not readable in-app
      // a joint release lists every group; the app counts it for each of them
      var groups = rel(c, "scanlation_group").map(function (g) { return g.attributes && g.attributes.name; }).filter(Boolean);
      var num = a.chapter ? parseFloat(a.chapter) : -1;
      var name = (a.volume ? "Vol. " + a.volume + " " : "") +
        (a.chapter ? "Ch. " + a.chapter : "Oneshot") + (a.title ? " - " + a.title : "");
      var key = a.chapter ? (a.volume || "") + "|" + a.chapter : "id|" + c.id;
      var alt = !!seen[key];
      seen[key] = true;
      out.push({
        url: c.id,
        name: name,
        number: isNaN(num) ? -1 : num,
        scanlator: groups.length ? groups.join(", ") : null,
        date_upload: Date.parse(a.publishAt) || 0,
        alt: alt
      });
    });
    offset += limit;
  }
  return out;
}

function pageList(chapterId) {
  var j = getJson(API + "/at-home/server/" + chapterId);
  var ch = j.chapter;
  return (ch.data || []).map(function (f) { return j.baseUrl + "/data/" + ch.hash + "/" + f; });
}

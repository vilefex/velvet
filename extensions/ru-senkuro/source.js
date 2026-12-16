// Senkuro (Russian) - GraphQL API used by the site's "tachiyomi" endpoints.
// senkuro.com never serves 18+ through that API (the extension is "safe"); the adult catalogue lives on the sister
// site Senkognito, which speaks the very same API with its own App-Id. With "Show 18+ content" on, Senkognito's
// catalogue is merged into the lists. Its titles and chapters carry the "g~" prefix so later calls know the host.
var HOSTS = {
  "": { site: "https://senkuro.com", gql: "https://api.senkuro.com/graphql", app: "4026531840100" },
  "g~": { site: "https://senkognito.com", gql: "https://api.senkognito.com/graphql", app: "5033164800100" }
};
var ADULT = "g~";
var PAGE = 10;
var SEP = ",,";

var Q_SEARCH = "query searchTachiyomiManga($query: String, $type: MangaTachiyomiSearchTypeFilter, $status: MangaTachiyomiSearchStatusFilter, $rating: MangaTachiyomiSearchRatingFilter, $format: MangaTachiyomiSearchFormatFilter, $translationStatus: MangaTachiyomiSearchTranslationStatusFilter, $label: MangaTachiyomiSearchLabelFilter, $orderBy: MangaTachiyomiOrder, $offset: Int) { mangaTachiyomiSearch(query: $query, type: $type, status: $status, rating: $rating, format: $format, translationStatus: $translationStatus, label: $label, orderBy: $orderBy, offset: $offset) { mangas { id slug originalName { lang content } titles { lang content } alternativeNames { lang content } cover { original { url } } } } }";
var Q_DETAILS = "query fetchTachiyomiManga($mangaId: ID!) { mangaTachiyomiInfo(mangaId: $mangaId) { id slug originalName { lang content } titles { lang content } alternativeNames { lang content } localizations { lang description } type rating status formats labels { id rootId slug titles { lang content } } translationStatus cover { original { url } } mainStaff { roles person { name } } } }";
var Q_CHAPTERS = "query fetchTachiyomiChapters($mangaId: ID!) { mangaTachiyomiChapters(mangaId: $mangaId) { message chapters { id slug branchId name teamIds number volume createdAt updatedAt } teams { id slug name } } }";
var Q_PAGES = "query fetchTachiyomiChapterPages($mangaId: ID!, $chapterId: ID!) { mangaTachiyomiChapterPages(mangaId: $mangaId, chapterId: $chapterId) { pages { url } } }";

function gql(op, query, variables, pfx) {
  var h = HOSTS[pfx || ""];
  var res = velvet.fetch({ url: h.gql, method: "POST", headers: {
    "Content-Type": "application/json", "Accept": "application/json",
    "App-Id": h.app, "App-Version": "060626",
    "Origin": h.site, "Referer": h.site + "/" },
    body: JSON.stringify({ operationName: op, query: query, variables: variables }) });
  if (res.status >= 400) throw new Error("Senkuro: HTTP " + res.status);
  var j = JSON.parse(res.body);
  if (j.errors && j.errors.length) throw new Error("Senkuro: " + j.errors[0].message);
  return j.data;
}

function pickTitle(m) {
  function by(lang) { var t = (m.titles || []).filter(function (x) { return x.lang === lang; })[0]; return t && t.content; }
  return by("RU") || by("EN") || ((m.titles || [])[0] || {}).content || (m.originalName && m.originalName.content) || m.slug;
}

function toManga(m, pfx) {
  return { url: (pfx || "") + m.id + SEP + m.slug, title: pickTitle(m),
    cover_url: m.cover && m.cover.original ? m.cover.original.url : null };
}

function adult() { return !!(velvet.settings && velvet.settings.adult === "1"); }

// "g~<id>,,<slug>[,,<chapterId>,,<chapterSlug>]" -> host prefix and the parts
function parse(url) {
  var pfx = url.indexOf(ADULT) === 0 ? ADULT : "";
  return { pfx: pfx, p: url.substring(pfx.length).split(SEP) };
}

function searchAt(vars, pfx) {
  var d = gql("searchTachiyomiManga", Q_SEARCH, vars, pfx);
  return d.mangaTachiyomiSearch.mangas.map(function (m) { return toManga(m, pfx); });
}

function search(vars) {
  var a = searchAt(vars, "");
  var out = a;
  var more = a.length >= PAGE;
  if (adult()) {
    try {
      var b = searchAt(vars, ADULT);
      more = more || b.length >= PAGE;
      // interleave both catalogues; a title present on both sites is listed once
      var seen = {};
      out = [];
      for (var i = 0; i < Math.max(a.length, b.length); i++) {
        [a[i], b[i]].forEach(function (m) {
          if (!m) return;
          var key = m.title.toLowerCase();
          if (seen[key]) return;
          seen[key] = true;
          out.push(m);
        });
      }
    } catch (e) { velvet.log("Senkuro: 18+ list not loaded: " + e); }
  }
  return { mangas: out, has_next: more };
}

function popularManga(page) {
  return search({ orderBy: { direction: "DESC", field: "POPULARITY_SCORE" }, offset: (page - 1) * PAGE });
}
function latestUpdates(page) { return popularManga(page); } // no "latest" ordering is exposed
function searchManga(args) {
  return search({ query: args.query, orderBy: { direction: "DESC", field: "POPULARITY_SCORE" }, offset: (args.page - 1) * PAGE });
}

var TYPES = { MANGA: "Манга", MANHWA: "Манхва", MANHUA: "Маньхуа", COMICS: "Комикс", OEL_MANGA: "OEL Манга", RU_MANGA: "РуМанга" };
var AGES = { GENERAL: "0+", SENSITIVE: "12+", QUESTIONABLE: "16+", EXPLICIT: "18+" };

function mangaDetails(url) {
  var u = parse(url);
  var m = gql("fetchTachiyomiManga", Q_DETAILS, { mangaId: u.p[0] }, u.pfx).mangaTachiyomiInfo;
  if (!m) throw new Error("Senkuro: не найдено");
  var out = toManga(m, u.pfx);
  var staff = m.mainStaff || [];
  function who(roles) {
    return staff.filter(function (s) { return s.roles.some(function (r) { return roles.indexOf(r) >= 0; }); })
      .map(function (s) { return s.person.name; }).join(", ") || null;
  }
  out.author = who(["STORY", "STORY_AND_ART", "ORIGINAL_CREATOR"]);
  out.artist = who(["ART", "STORY_AND_ART"]);
  var alt = (m.alternativeNames || []).map(function (a) { return a.content; }).join(" / ");
  var loc = (m.localizations || []).filter(function (l) { return l.lang === "RU"; })[0];
  out.description = (alt ? "Альтернативные названия:\n" + alt + "\n\n" : "") + ((loc && loc.description) || "");
  var g = [];
  if (TYPES[m.type]) g.push(TYPES[m.type]);
  if (AGES[m.rating]) g.push(AGES[m.rating]);
  (m.labels || []).forEach(function (l) {
    var t = (l.titles || []).filter(function (x) { return x.lang === "RU"; })[0];
    if (t && t.content) g.push(t.content.charAt(0).toUpperCase() + t.content.slice(1));
  });
  out.genres = g;
  out.status = { FINISHED: "completed", ONGOING: "ongoing", ANNOUNCE: "ongoing", HIATUS: "hiatus", CANCELLED: "cancelled" }[m.status] || "unknown";
  return out;
}

function chapterList(url) {
  var u = parse(url);
  var d = gql("fetchTachiyomiChapters", Q_CHAPTERS, { mangaId: u.p[0] }, u.pfx).mangaTachiyomiChapters;
  var teams = {};
  (d.teams || []).forEach(function (t) { teams[t.id] = t.name; });
  var seen = {}, list = [];
  (d.chapters || []).forEach(function (c) {
    var key = c.volume + "|" + c.number;
    if (seen[key]) return; // several translation branches: keep the first one
    seen[key] = 1;
    list.push(c);
  });
  list.sort(function (a, b) {
    return (parseFloat(b.volume) - parseFloat(a.volume)) || (parseFloat(b.number) - parseFloat(a.number)) || 0;
  });
  return list.map(function (c) {
    return {
      url: url + SEP + c.id + SEP + c.slug,
      name: "Том " + c.volume + ". Глава " + c.number + (c.name ? " " + c.name : ""),
      number: parseFloat(c.number),
      scanlator: (c.teamIds || []).map(function (t) { return teams[t]; }).filter(Boolean).join(", ") || null,
      date_upload: Date.parse((c.updatedAt || c.createdAt || "").replace(/(\d)$/, "$1Z")) || 0
    };
  });
}

function pageList(chapterUrl) {
  var u = parse(chapterUrl), p = u.p;
  var d = gql("fetchTachiyomiChapterPages", Q_PAGES, { mangaId: p[0], chapterId: p[2] }, u.pfx);
  return d.mangaTachiyomiChapterPages.pages.map(function (x) { return x.url; });
}

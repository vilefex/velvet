// Senkuro (Russian) - GraphQL API. Catalogue, search and details use the site's "tachiyomi" endpoints; chapters,
// pages and "latest" use the queries the site itself runs, because the tachiyomi ones serve a stale cache and
// lack newly released chapters.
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
var Q_MANGA = "query manga($slug: String) { manga(slug: $slug) { id slug branches { id lang primaryBranch } } }";
var Q_BRANCH = "query mangaChapters($branchId: ID!, $after: String) { mangaChapters(branchId: $branchId, first: 100, after: $after, orderBy: { field: NUMBER, direction: DESC }) { pageInfo { hasNextPage endCursor } edges { node { id slug name number volume createdAt teams { name } } } } }";
var Q_CHAPTER = "query mangaChapter($slug: String!) { mangaChapter(slug: $slug) { pages { image { original { url } } } } }";
var Q_LATEST_SKIP = "query latestSkip($first: Int, $after: String) { mangas(first: $first, after: $after, orderBy: { field: LAST_CHAPTER_AT, direction: DESC }, chapters: { start: 1 }) { pageInfo { hasNextPage endCursor } edges { node { id } } } }";
var Q_LATEST = "query latest($first: Int, $after: String) { mangas(first: $first, after: $after, orderBy: { field: LAST_CHAPTER_AT, direction: DESC }, chapters: { start: 1 }) { pageInfo { hasNextPage } edges { node { id slug originalName { lang content } titles { lang content } cover { original { url } } } } } }";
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
var LATEST_PAGE = 20;
function latestAt(page, pfx) {
  var skip = (page - 1) * LATEST_PAGE, after = null;
  while (skip > 0) { // the API only has cursors: walk to the start of the requested page
    var step = Math.min(skip, 100);
    var w = gql("latestSkip", Q_LATEST_SKIP, { first: step, after: after }, pfx).mangas;
    if (!w.pageInfo.hasNextPage) return { mangas: [], has_next: false };
    after = w.pageInfo.endCursor;
    skip -= step;
  }
  var c = gql("latest", Q_LATEST, { first: LATEST_PAGE, after: after }, pfx).mangas;
  return { mangas: c.edges.map(function (e) { return toManga(e.node, pfx); }), has_next: c.pageInfo.hasNextPage };
}
function latestUpdates(page) {
  var out = latestAt(page, "");
  if (adult()) {
    try {
      var b = latestAt(page, ADULT), seen = {}, mixed = [];
      for (var i = 0; i < Math.max(out.mangas.length, b.mangas.length); i++) {
        [out.mangas[i], b.mangas[i]].forEach(function (m) {
          if (!m || seen[m.title.toLowerCase()]) return;
          seen[m.title.toLowerCase()] = true;
          mixed.push(m);
        });
      }
      out = { mangas: mixed, has_next: out.has_next || b.has_next };
    } catch (e) { velvet.log("Senkuro: 18+ latest not loaded: " + e); }
  }
  return out;
}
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

function isoDate(s) { return Date.parse(String(s || "").replace(/(\d)$/, "$1Z")) || 0; }

// The title as the site itself knows it (with its translation branches); follows a changed slug.
function findManga(u) {
  var m = gql("manga", Q_MANGA, { slug: u.p[1] }, u.pfx).manga;
  if (m && m.id === u.p[0]) return m;
  var info = gql("fetchTachiyomiManga", Q_DETAILS, { mangaId: u.p[0] }, u.pfx).mangaTachiyomiInfo;
  m = info && gql("manga", Q_MANGA, { slug: info.slug }, u.pfx).manga;
  if (!m) throw new Error("Senkuro: не найдено");
  return m;
}

function branchChapters(branchId, pfx) {
  var out = [], after = null;
  for (var page = 0; page < 100; page++) {
    var c = gql("mangaChapters", Q_BRANCH, { branchId: branchId, after: after }, pfx).mangaChapters;
    c.edges.forEach(function (e) {
      var n = e.node;
      n.teamNames = (n.teams || []).map(function (t) { return t.name; });
      out.push(n);
    });
    if (!c.pageInfo.hasNextPage) break;
    after = c.pageInfo.endCursor;
  }
  return out;
}

// Stale, but still answers when the site's own queries are refused (e.g. region restrictions).
function cachedChapters(u) {
  var d = gql("fetchTachiyomiChapters", Q_CHAPTERS, { mangaId: u.p[0] }, u.pfx).mangaTachiyomiChapters;
  var teams = {};
  (d.teams || []).forEach(function (t) { teams[t.id] = t.name; });
  return (d.chapters || []).map(function (c) {
    c.teamNames = (c.teamIds || []).map(function (t) { return teams[t]; }).filter(Boolean);
    return c;
  });
}

function chapterList(url) {
  var u = parse(url);
  var all = [], failure = null;
  try {
    var branches = findManga(u).branches || [];
    var ru = branches.filter(function (b) { return b.lang === "RU"; });
    (ru.length ? ru : branches)
      .sort(function (a, b) { return (b.primaryBranch ? 1 : 0) - (a.primaryBranch ? 1 : 0); })
      .forEach(function (b) { all = all.concat(branchChapters(b.id, u.pfx)); });
  } catch (e) { failure = e; all = []; }
  if (!all.length) {
    try { all = cachedChapters(u); } catch (e) { throw failure || e; }
    if (!all.length && failure) throw failure;
  }
  // one entry per chapter; other translations are `alt` and can be picked with the Translator button
  var seen = {};
  var list = all.map(function (c) {
    var key = c.volume + "|" + c.number;
    var alt = !!seen[key];
    seen[key] = true;
    return { c: c, alt: alt };
  });
  list.sort(function (a, b) {
    return (parseFloat(b.c.volume) - parseFloat(a.c.volume)) || (parseFloat(b.c.number) - parseFloat(a.c.number)) || 0;
  });
  return list.map(function (x) {
    var c = x.c;
    return {
      url: url + SEP + c.id + SEP + c.slug,
      name: "Том " + c.volume + ". Глава " + c.number + (c.name ? " " + c.name : ""),
      number: parseFloat(c.number),
      scanlator: c.teamNames.join(", ") || null,
      date_upload: isoDate(c.createdAt),
      alt: x.alt
    };
  });
}

function pageList(chapterUrl) {
  var u = parse(chapterUrl), p = u.p;
  try {
    var ch = gql("mangaChapter", Q_CHAPTER, { slug: p[3] }, u.pfx).mangaChapter;
    var urls = ch.pages.map(function (x) { return x.image.original.url; });
    if (urls.length) return urls;
  } catch (e) { velvet.log("Senkuro: " + e); }
  var d = gql("fetchTachiyomiChapterPages", Q_PAGES, { mangaId: p[0], chapterId: p[2] }, u.pfx);
  return d.mangaTachiyomiChapterPages.pages.map(function (x) { return x.url; })
    .filter(function (x) { return x.indexOf("/system/tachiyomi-") < 0; }); // the API's advertising page
}

// ---------------------------------------------------------------- account

// A title link picked from a page ("import from this page")
function linkToUrl(href) {
  var m = /\/manga\/([a-z0-9-]+)\/?(?:[?#].*)?$/i.exec(href);
  if (!m) return null;
  var pfx = /\/\/(www\.)?senkognito\./.test(href) ? ADULT : "";
  var found = gql("manga", Q_MANGA, { slug: m[1] }, pfx).manga;
  return found ? pfx + found.id + SEP + found.slug : null;
}

// Runs inside the signed-in Senkuro page (not in the extension sandbox) and returns the bookmark lists.
function accountScript() {
  return [
    "const cookie = document.cookie.match(/(?:^|;\\s*)access_token=([^;]+)/);",
    "if (!cookie) return JSON.stringify({ error: 'Сначала войдите в аккаунт Senkuro' });",
    "const host = location.hostname.replace(/^www\\./, '');",
    "const adult = host.startsWith('senkognito.') ? 'g~' : '';",
    "async function gql(query, variables) {",
    "  const res = await fetch('https://api.' + host + '/graphql', { method: 'POST', credentials: 'include',",
    "    headers: { 'Content-Type': 'application/json', 'Authorization': 'Bearer ' + decodeURIComponent(cookie[1]) },",
    "    body: JSON.stringify({ query, variables }) });",
    "  const json = await res.json();",
    "  if (json.errors && json.errors.length) throw new Error(json.errors[0].message);",
    "  return json.data;",
    "}",
    "try {",
    "  const viewer = (await gql('{ viewer { user { id name slug } userBookmarkCollections { id name entityType } } }')).viewer;",
    "  if (!viewer.user) return JSON.stringify({ error: 'Сначала войдите в аккаунт Senkuro' });",
    "  const names = {};",
    "  for (const c of viewer.userBookmarkCollections || []) if (c.entityType === 'MANGA') names[c.id] = c.name;",
    "  const lists = {};",
    "  let after = null;",
    "  for (let page = 0; page < 500; page++) {",
    "    const data = (await gql('query($userId: ID!, $after: String) { userBookmarks(first: 20, after: $after, userId: $userId, subjectType: MANGA) { pageInfo { hasNextPage endCursor } edges { node { collectionId entity { ... on Manga { id slug originalName { content } titles { lang content } cover { original { url } } } } } } } }',",
    "      { userId: viewer.user.id, after })).userBookmarks;",
    "    for (const { node } of data.edges) {",
    "      const m = node.entity;",
    "      if (!m || !m.id) continue;",
    "      const by = lang => ((m.titles || []).find(t => t.lang === lang) || {}).content;",
    "      const list = names[node.collectionId] || 'Senkuro';",
    "      (lists[list] = lists[list] || []).push({ url: adult + m.id + ',,' + m.slug,",
    "        title: by('RU') || by('EN') || (m.originalName || {}).content || m.slug,",
    "        cover_url: m.cover && m.cover.original ? m.cover.original.url : null });",
    "    }",
    "    if (!data.pageInfo.hasNextPage) break;",
    "    after = data.pageInfo.endCursor;",
    "  }",
    "  return JSON.stringify({ username: viewer.user.name || viewer.user.slug,",
    "    lists: Object.keys(lists).map(name => ({ name, items: lists[name] })) });",
    "} catch (e) {",
    "  return JSON.stringify({ error: 'Senkuro: ' + e.message });",
    "}"
  ].join("\n");
}

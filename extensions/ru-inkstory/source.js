// InkStory (Russian) - TanStack Start "server functions" with seroval-encoded payloads.
// Pages are served XOR-obfuscated from static.inuko.me (uuid with an "x" at index 14); the Velvet
// core de-obfuscates them while downloading (core/src/net.rs). Every translator's upload is listed;
// the first one per chapter is the default, the others are marked `alt` and are picked in the app.
var BASE = "https://inkstory.net";
// 18+ (erotica / pornography) is not served on inkstory.net at all: it lives on the sister site PureManga that runs
// the very same API. With "Show 18+ content" on, its adult catalogue is merged into the lists. Its titles and chapters
// carry the "pm~" prefix so every later call knows which host to ask.
var ADULT_BASE = "https://puremanga.me";
var PM = "pm~";
var SIZE = 40;
var FN_CATALOGUE = "5e920c6f2538a89f74b8cc297001d862340f690c4684e8ab6c14522960998b2e";
var FN_BOOK = "f1eb190aebb53f98ebd70df7ef5ec57105819b52503dba8d8943811d2bced2f2";
var FN_CHAPTERS = "1c9d8e028fe5eab8c867ee5fc39b0a75acc20270c6cecf479cfd582404e947bc";
var FN_CHAPTER = "c342d30c43b5931eec428542eb9d2bf68431a41a046ae931929f8f018d7f5505";
var RESTRICTIONS = ["NONE", "AUTHORIZED_ONLY", "LIBRARY_ONLY"];

// ---- seroval ---------------------------------------------------------------
var ESC = { '"': '\\"', "\\": "\\\\", "\n": "\\n", "\r": "\\r", "\b": "\\b", "\t": "\\t", "\f": "\\f", "<": "\\x3C", "\u2028": "\\u2028", "\u2029": "\\u2029" };
var UNESC = {};
Object.keys(ESC).forEach(function (k) { UNESC[ESC[k]] = k; });

function escapeStr(s) { return s.replace(/["\\\n\r\b\t\f<\u2028\u2029]/g, function (c) { return ESC[c]; }); }
function unescapeStr(s) { return s.replace(/\\(?:["\\nrbtf]|x3C|u2028|u2029)/g, function (m) { return UNESC[m]; }); }

function serovalPayload(data) {
  var next = 0;
  function node(v) {
    if (v === null || v === undefined) return { t: 2, s: 0 };
    if (Array.isArray(v)) { var ai = next++; return { t: 9, i: ai, a: v.map(node), o: 0 }; }
    if (typeof v === "object") {
      var oi = next++, keys = Object.keys(v);
      return { t: 10, i: oi, p: { k: keys, v: keys.map(function (k) { return node(v[k]); }) }, o: 0 };
    }
    if (typeof v === "string") return { t: 1, s: escapeStr(v) };
    if (typeof v === "boolean") return { t: 2, s: v ? 2 : 3 };
    return { t: 0, s: v };
  }
  return JSON.stringify({ t: node({ data: data }), f: 127, m: [] });
}

function serovalResult(root) {
  var refs = {};
  function decode(n) {
    var val;
    switch (n.t) {
      case 0: val = n.s; break;
      case 1: val = unescapeStr(n.s); break;
      case 2: val = n.s === 2 ? true : n.s === 3 ? false : null; break;
      case 4: return refs[n.i];
      case 9: val = n.a.map(decode); break;
      case 10: case 11:
        val = {};
        for (var i = 0; i < n.p.k.length; i++) val[n.p.k[i]] = decode(n.p.v[i]);
        break;
      default: throw new Error("Unsupported seroval node " + n.t);
    }
    if (n.i !== undefined) refs[n.i] = val;
    return val;
  }
  var keys = root.p.k, vals = root.p.v;
  var result = decode(vals[keys.indexOf("result")]);
  if (result !== null) return result;
  var ei = keys.indexOf("error");
  if (ei >= 0 && vals[ei].t === 10 && vals[ei].p.k.indexOf("isNotFound") >= 0) return null;
  throw new Error("InkStory: server error");
}

function adult() { return !!(velvet.settings && velvet.settings.adult === "1"); }
function hostOf(u) {
  return u.indexOf(PM) === 0 ? { base: ADULT_BASE, pfx: PM, id: u.substring(PM.length) } : { base: BASE, pfx: "", id: u };
}

function serverFn(id, data, base) {
  base = base || BASE;
  var url = base + "/_serverFn/" + id + "?payload=" + encodeURIComponent(serovalPayload(data));
  var res = velvet.fetch({ url: url, headers: { "Accept": "application/json", "x-tsr-serverFn": "true" } });
  if (res.status >= 400) throw new Error("InkStory: HTTP " + res.status);
  var body = res.body;
  if (body.charAt(0) !== "{") throw new Error("InkStory: сайт показал проверку Anubis. Пройдите её в браузере и повторите. [[verify:" + base + "/]]");
  return serovalResult(JSON.parse(body));
}

// ---- mapping ---------------------------------------------------------------
function bookTitle(b) {
  var n = b.name || {};
  return n.ru || n.en || n.original || b.slug;
}

function toManga(b, pfx) { return { url: (pfx || "") + b.slug, title: bookTitle(b), cover_url: b.poster || null }; }

function catalogueAt(base, pfx, input, page) {
  var r = serverFn(FN_CATALOGUE, input, base);
  return { mangas: (r.books || []).map(function (b) { return toManga(b, pfx); }), has_next: page * SIZE < (r.total || 0) };
}

function interleave(a, b) {
  var out = [];
  for (var i = 0; i < Math.max(a.length, b.length); i++) {
    if (i < a.length) out.push(a[i]);
    if (i < b.length) out.push(b[i]);
  }
  return out;
}

function catalogue(input, page) {
  var out = catalogueAt(BASE, "", input, page);
  if (adult()) {
    try {
      var wide = {};
      Object.keys(input).forEach(function (k) { wide[k] = input[k]; });
      wide.contentStatus = ["EROTIC", "PORNOGRAPHIC"]; // the SAFE / UNSAFE titles are already in the regular list
      var x = catalogueAt(ADULT_BASE, PM, wide, page);
      out = { mangas: interleave(out.mangas, x.mangas), has_next: out.has_next || x.has_next };
    } catch (e) { velvet.log("InkStory: 18+ list not loaded: " + e); }
  }
  return out;
}

function popularManga(page) {
  return catalogue({ size: SIZE, page: page - 1, sort: "viewsCount", orderBy: "desc", readingRestriction: RESTRICTIONS }, page);
}
function latestUpdates(page) {
  return catalogue({ size: SIZE, page: page - 1, sort: "latestChapterAt", orderBy: "desc", readingRestriction: RESTRICTIONS }, page);
}
function searchManga(args) {
  return catalogue({ size: SIZE, page: args.page - 1, sort: "viewsCount", orderBy: "desc",
    readingRestriction: RESTRICTIONS, search: args.query.trim() }, args.page);
}

function getBook(slug) {
  var h = hostOf(slug);
  var b = serverFn(FN_BOOK, { slug: h.id, createView: false }, h.base);
  if (!b) throw new Error("Не найдено");
  return b;
}

function people(rels, type) {
  var seen = {}, out = [];
  (rels || []).filter(function (r) { return r.type === type; }).reverse().forEach(function (r) {
    var n = (r.publisher.name || "").trim();
    if (n && !seen[n]) { seen[n] = 1; out.push(n); }
  });
  return out.length ? out.join(", ") : null;
}

var FORMATS = { FOURTH_KOMA: "Ёнкома", DOUJINSHI: "Додзинси", COMPILATION: "Сборник", COLORED: "Цветной", SINGLE: "Сингл", WEB: "Веб", WEBTOON: "Вебтун", ARTBOOK: "Артбук", LIGHT: "Печать" };

function mangaDetails(slug) {
  var b = getBook(slug);
  var m = toManga(b, hostOf(slug).pfx);
  var genres = [];
  (b.formats || []).forEach(function (f) { if (FORMATS[f]) genres.push(FORMATS[f]); });
  ["GENRE", "TAG"].forEach(function (kind) {
    (b.labels || []).forEach(function (l) { if (l.kind === kind && genres.indexOf(l.name) < 0) genres.push(l.name); });
  });
  var alt = []
    .concat(b.name ? [b.name.ru, b.name.en, b.name.original] : [])
    .concat((b.altNames || []).map(function (a) { return a.name; }))
    .filter(function (t, i, a) { return t && t !== m.title && a.indexOf(t) === i; });
  var desc = (b.description || "");
  if (b.averageRating && b.ratingVotesCount) desc = "★ " + b.averageRating.toFixed(1) + " (" + b.ratingVotesCount + ")\n\n" + desc;
  if (alt.length) desc += "\n\nДругие названия:\n" + alt.join(" / ");
  m.author = people(b.relations, "AUTHOR");
  m.artist = people(b.relations, "ARTIST");
  m.description = desc || null;
  m.genres = genres;
  m.status = { ONGOING: "ongoing", DONE: "completed", FROZEN: "hiatus" }[b.status] || "unknown";
  return m;
}

function fmtNum(n) { return String(n).replace(/\.0$/, ""); }

function chapterList(slug) {
  var h = hostOf(slug);
  var book = getBook(slug);
  var list = serverFn(FN_CHAPTERS, book.id, h.base);
  var order = {}, teams = {};
  (list.branches || []).forEach(function (b, i) {
    order[b.id] = i;
    teams[b.id] = (b.publishers || []).map(function (p) { return (p.name || "").trim(); }).filter(Boolean).join(", ");
  });
  function rank(c) { return order[c.branchId] === undefined ? 1e9 : order[c.branchId]; }
  // One stable name per translation (branch); the per-chapter field is only a fallback. Without it a
  // translator's chapters could be spread over several spellings and the picker would count them apart.
  function team(c) { return teams[c.branchId] || (c.publisherNames || "").trim() || null; }
  var chapters = list.chapters || [];
  // Chapters of different translations are "the same chapter" when their number matches. Numbers are
  // only combined with the volume when a translation repeats a number (numbering restarts per volume).
  var perBranch = {}, byVolume = false;
  chapters.forEach(function (c) {
    var k = c.branchId + "|" + c.number;
    if (perBranch[k]) byVolume = true;
    perBranch[k] = true;
  });
  var groups = {}, keys = [];
  chapters.forEach(function (c) {
    var key = (byVolume ? (c.volume === null || c.volume === undefined ? "" : c.volume) + "|" : "") + c.number;
    if (!groups[key]) { groups[key] = []; keys.push(key); }
    groups[key].push(c);
  });
  var out = [];
  keys.forEach(function (k) {
    var uploads = groups[k].slice().sort(function (a, b) { return rank(a) - rank(b); });
    var primary = uploads[0].branchId; // the translation the site lists first is the default
    uploads.forEach(function (c) {
      var name = [c.volume !== null && c.volume !== undefined ? "Том " + fmtNum(c.volume) : "", c.title || ""].join(" ").trim();
      out.push({
        url: h.pfx + c.id,
        name: name || "Глава " + fmtNum(c.number),
        number: c.number,
        scanlator: team(c),
        date_upload: Date.parse(c.createdAt) || 0,
        // only another translation's upload is an alternative: a translation never hides its own chapters
        alt: c.branchId !== primary
      });
    });
  });
  return out;
}

function pageList(chapterId) {
  var h = hostOf(chapterId);
  var r = serverFn(FN_CHAPTER, { id: h.id, createView: false }, h.base);
  if (!r) throw new Error("Не найдено");
  return (r.pages || []).slice().sort(function (a, b) { return a.index - b.index; })
    .map(function (p) { return p.image; });
}

// A title link picked from a page ("import from this page"); returns the title's key or null.
function linkToUrl(href) {
  var m = /^https?:\/\/([^\/]+)\/(?:content|book|books)\/([a-z0-9_-]+)\/?(?:[?#].*)?$/i.exec(href);
  return m ? (/puremanga/.test(m[1]) ? PM : "") + m[2] : null;
}

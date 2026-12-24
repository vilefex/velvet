// Remanga (Russian) - public v2 JSON API. Paid / locked chapters are skipped.
var SITE = "https://remanga.org";
var API = "https://api.remanga.org/api";
var COUNT = 30;

function api(path) {
  var res = velvet.fetch({ url: API + path, headers: {
    "Accept": "application/json", "Origin": SITE, "Referer": SITE + "/" } });
  if (res.status === 401) throw new Error("Remanga: нужна авторизация");
  if (res.status >= 400) throw new Error("Remanga: HTTP " + res.status);
  return JSON.parse(res.body);
}

function abs(u) {
  if (!u) return null;
  if (u.indexOf("http") === 0) return u;
  return SITE + (u.charAt(0) === "/" ? "" : "/") + u;
}

function toManga(t) {
  return { url: t.dir, title: t.main_name || t.secondary_name || t.dir,
    cover_url: t.cover ? abs(t.cover.high || t.cover.mid || t.cover.low) : null };
}

function catalog(ordering, page) {
  var j = api("/v2/search/catalog/?page=" + page + "&count=" + COUNT + "&ordering=" + ordering);
  return { mangas: (j.results || []).map(toManga), has_next: !!j.next };
}

function popularManga(page) { return catalog("-views", page); }
function latestUpdates(page) { return catalog("-chapter_date", page); }
function searchManga(args) {
  var j = api("/v2/search/?query=" + encodeURIComponent(args.query) + "&page=" + args.page + "&count=" + COUNT);
  var meta = j.meta || {};
  return { mangas: (j.results || []).map(toManga), has_next: meta.page > 0 && meta.page < meta.total_pages };
}

function parseDate(s) {
  if (!s) return 0;
  // the API sometimes omits the UTC offset
  return Date.parse(/(Z|[+-]\d\d:?\d\d)$/.test(s) ? s : s + "Z") || 0;
}

function title(dir) {
  var j = api("/v2/titles/" + dir + "/");
  return j.content || j;
}

function names(list) {
  return (list || []).map(function (x) { return x.name; }).filter(Boolean).join(", ");
}

function stripHtml(s) {
  return velvet.select("<div>" + s + "</div>", "div")[0].text;
}

function mangaDetails(dir) {
  var t = title(dir);
  var out = toManga(t);
  if (!out.cover_url && t.img) out.cover_url = abs(t.img.high || t.img.mid || t.img.low);
  out.title = t.main_name || t.secondary_name || dir;
  out.description = t.description ? stripHtml(t.description) : null;
  out.genres = (t.genres || []).concat(t.categories || []).map(function (x) { return x.name; }).filter(Boolean);
  var c = t.creators;
  if (Array.isArray(c)) out.author = names(c) || null;
  else if (c) { out.author = names(c["1"]) || null; out.artist = names(c["2"]) || null; }
  out.status = { 1: "completed", 2: "ongoing", 3: "hiatus", 4: "cancelled", 5: "cancelled" }[t.status && t.status.id] || "unknown";
  return out;
}

function chapterList(dir) {
  var t = title(dir);
  var branch = (t.branches || [])[0]; // the main translation branch
  if (!branch) return [];
  var publisher = branch.publishers && branch.publishers[0] ? branch.publishers[0].name : null;
  var out = [], page = 1;
  while (page < 200) {
    var j = api("/v2/titles/chapters/?branch_id=" + branch.id + "&ordering=-index&page=" + page + "&count=100");
    (j.results || []).forEach(function (c) {
      if (c.is_paid && !c.is_bought) return;
      var n = parseFloat(c.chapter);
      out.push({
        url: String(c.id),
        name: (c.tome !== null && c.tome !== undefined ? "Том " + c.tome + ". " : "") + "Глава " + c.chapter + (c.name ? " " + c.name : ""),
        number: isNaN(n) ? -1 : n,
        scanlator: c.publishers && c.publishers[0] ? c.publishers[0].name : publisher,
        date_upload: parseDate(c.upload_date)
      });
    });
    if (!j.next || !(j.results || []).length) break;
    page++;
  }
  return out;
}

function pageList(chapterId) {
  var d = api("/v2/titles/chapters/" + chapterId + "/");
  d = d.content || d;
  var base = ((d.server && d.server.link) || SITE + "/").replace(/\/$/, "");
  var pages = [];
  (d.pages || []).forEach(function (grp) { (Array.isArray(grp) ? grp : [grp]).forEach(function (p) { pages.push(p); }); });
  pages.sort(function (a, b) { return a.id - b.id; });
  if (!pages.length) throw new Error("Remanga: глава недоступна (платная или удалена)");
  return pages.map(function (p) {
    return p.link.indexOf("http") === 0 ? p.link : base + "/" + p.link.replace(/^\//, "");
  });
}

// A title link picked from a page ("import from this page"); returns the title's key or null.
function linkToUrl(href) {
  var m = /^https?:\/\/[^\/]+\/manga\/([a-z0-9_-]+)(?:\/main)?\/?(?:[?#].*)?$/i.exec(href);
  return m ? m[1] : null;
}

// Example Velvet JS extension. It runs in QuickJS inside the Rust core.
// Available host API:
//   velvet.fetch(urlOrRequest) -> { status, url, headers, body }
//   velvet.select(html, css)   -> [{ text, html, attrs }]
// Functions below are called synchronously; return plain JSON-able values.

var BASE = "https://example.org";

function listing(path) {
  var res = velvet.fetch(BASE + path);
  var cards = velvet.select(res.body, ".card");
  var mangas = [];
  for (var i = 0; i < cards.length; i++) {
    var link = velvet.select(cards[i].html, "a.title")[0];
    var img = velvet.select(cards[i].html, "img")[0];
    if (!link) continue;
    mangas.push({
      url: BASE + link.attrs.href,
      title: link.text,
      cover_url: img ? img.attrs.src : null
    });
  }
  return { mangas: mangas, has_next: velvet.select(res.body, "a.next").length > 0 };
}

function popularManga(page) { return listing("/popular?page=" + page); }
function latestUpdates(page) { return listing("/latest?page=" + page); }
function searchManga(args) {
  return listing("/search?q=" + encodeURIComponent(args.query) + "&page=" + args.page);
}

function mangaDetails(url) {
  var html = velvet.fetch(url).body;
  var title = velvet.select(html, "h1")[0];
  var desc = velvet.select(html, ".description")[0];
  return {
    url: url,
    title: title ? title.text : "",
    description: desc ? desc.text : null,
    genres: velvet.select(html, ".genres a").map(function (n) { return n.text; }),
    status: "ongoing"
  };
}

function chapterList(url) {
  var html = velvet.fetch(url).body;
  return velvet.select(html, ".chapters a").map(function (a, i) {
    return { url: BASE + a.attrs.href, name: a.text, number: -1, date_upload: 0 };
  });
}

function pageList(chapterUrl) {
  var html = velvet.fetch(chapterUrl).body;
  return velvet.select(html, ".reader img").map(function (img) { return img.attrs.src; });
}

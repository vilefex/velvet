import UIKit
import WebKit

/// The in-app browser. It is used to pass a site's anti-bot check (Cloudflare, DDoS-Guard, Anubis, DLE guard),
/// to browse a source's site, to register / sign in there and to import the account's lists.
/// On "Done" the cookies it collected are handed to the Rust HTTP client, which then sends them with every
/// request the extensions make. It uses the same `User-Agent` as the core, because clearance cookies are
/// bound to it. Cookies and sign-ins persist in the default website data store.
final class WebVerifyViewController: UIViewController, WKNavigationDelegate, WKUIDelegate {
    /// What to do once the first page has loaded.
    enum Start { case browse, account, pageHint }

    private let url: URL
    private let source: SourceInfo?
    private var start: Start
    private let webView: WKWebView
    private var importButton: UIBarButtonItem?

    init(url: URL, source: SourceInfo? = nil, start: Start = .browse) {
        self.url = url
        self.source = source
        self.start = start
        let web = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
        web.customUserAgent = core.userAgent()
        web.allowsBackForwardNavigationGestures = true
        self.webView = web
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        title = url.host
        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(webView)
        // The page sits *between* the navigation bar and the toolbar. Stretched under them, the bars cover
        // the site's own fixed headers, bottom menus and sign-in buttons.
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            webView.topAnchor.constraint(equalTo: guide.topAnchor),
            webView.bottomAnchor.constraint(equalTo: guide.bottomAnchor),
            webView.leadingAnchor.constraint(equalTo: guide.leadingAnchor),
            webView.trailingAnchor.constraint(equalTo: guide.trailingAnchor),
        ])
        useOpaqueBars()
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Done", primaryAction: UIAction { [weak self] _ in
            self?.finish()
        })
        setUpToolbar()
        webView.load(URLRequest(url: url))
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        navigationController?.setToolbarHidden(false, animated: false)
    }

    /// Solid bars: nothing of the page shows (or seems to be hidden) behind them.
    private func useOpaqueBars() {
        let bar = UINavigationBarAppearance()
        bar.configureWithOpaqueBackground()
        navigationItem.standardAppearance = bar
        navigationItem.scrollEdgeAppearance = bar
        navigationItem.compactAppearance = bar

        let toolbar = UIToolbarAppearance()
        toolbar.configureWithOpaqueBackground()
        navigationController?.toolbar.standardAppearance = toolbar
        navigationController?.toolbar.scrollEdgeAppearance = toolbar
        navigationController?.toolbar.compactAppearance = toolbar
    }

    private func setUpToolbar() {
        func button(_ symbol: String, _ action: @escaping (WKWebView) -> Void) -> UIBarButtonItem {
            UIBarButtonItem(image: UIImage(systemName: symbol), primaryAction: UIAction { [weak self] _ in
                if let web = self?.webView { action(web) }
            })
        }
        var items = [
            button("chevron.backward") { $0.goBack() }, .fixedSpace(24),
            button("chevron.forward") { $0.goForward() }, .fixedSpace(24),
            button("arrow.clockwise") { $0.reload() }, .flexibleSpace(),
        ]
        if source != nil {
            let menu = UIMenu(children: [
                UIAction(title: "My account lists", image: UIImage(systemName: "person.crop.circle")) { [weak self] _ in
                    self?.importAccount()
                },
                UIAction(title: "Titles on this page", image: UIImage(systemName: "list.bullet.rectangle")) { [weak self] _ in
                    self?.importPage()
                },
            ])
            let item = UIBarButtonItem(title: "Import", menu: menu)
            importButton = item
            items.append(item)
        }
        toolbarItems = items
    }

    // MARK: Navigation

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        title = webView.url?.host ?? url.host
        let pending = start
        start = .browse
        switch pending {
        case .browse: break
        case .account: importAccount()
        case .pageHint:
            inform("Import from a page",
                   "Sign in if needed, open your bookmarks / favourites page on the site, then tap Import → Titles on this page.")
        }
    }

    /// Sign-in pages like to open new windows; load those here.
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if navigationAction.targetFrame == nil { webView.load(navigationAction.request) }
        return nil
    }

    // MARK: Import

    /// Scripts that touch the account only ever run on the source's own domains.
    private var isOnSourceSite: Bool {
        guard let source, let host = webView.url?.host, webView.url?.scheme == "https" else { return false }
        let own = [URL(string: source.baseUrl)?.host].compactMap { $0 } + source.domains
        return own.contains { host == $0 || host == "www." + $0 }
    }

    private func setBusy(_ busy: Bool) {
        importButton?.isEnabled = !busy
        importButton?.title = busy ? "Importing…" : "Import"
        webView.isUserInteractionEnabled = !busy
    }

    private func inform(_ title: String, _ message: String) {
        let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }

    private func importAccount() {
        guard let source else { return }
        guard isOnSourceSite else {
            inform("Open \(source.name) first", "Return to the source's site and try again.")
            return
        }
        setBusy(true)
        Task { @MainActor [self] in
            defer { setBusy(false) }
            do {
                guard let script = try await core.accountScript(sourceId: source.id) else {
                    inform("Import from a page",
                           "\(source.name) has no direct list import. Open your bookmarks page on the site, then tap Import → Titles on this page.")
                    return
                }
                let result = try await webView.callAsyncJavaScript(script, arguments: [:], in: nil, contentWorld: .page)
                guard let json = result as? String else {
                    inform("Import failed", "The site returned nothing.")
                    return
                }
                let summary = try core.importAccount(sourceId: source.id, json: json)
                try? core.setSetting(key: "account.\(source.id)", value: summary.username ?? "Signed in")
                imported(summary)
            } catch {
                showError(error, title: "Import failed")
            }
        }
    }

    /// Scrolls through the page (lists load lazily) and collects every link of the content.
    private static let collectLinks = """
    const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
    const found = new Map();
    const scroller = document.scrollingElement || document.documentElement;
    function collect() {
      for (const a of document.querySelectorAll('a[href]')) {
        if (a.closest('header, nav, footer, aside') || a.host !== location.host) continue;
        const img = a.querySelector('img');
        const text = a.getAttribute('title') || (img && img.alt) || a.innerText || '';
        const title = text.split('\\n').map(s => s.trim()).find(s => s.length > 1) || '';
        const src = img ? (img.currentSrc || img.src) : '';
        const item = found.get(a.href) || { href: a.href, title: '', cover_url: null };
        item.title = item.title || title;
        item.cover_url = item.cover_url || (src.startsWith('http') ? src : null);
        found.set(a.href, item);
      }
    }
    let idle = 0, last = '';
    for (let step = 0; step < 400 && idle < 6; step++) {
      collect();
      window.scrollBy(0, window.innerHeight * 0.8);
      await sleep(300);
      const atEnd = window.scrollY + window.innerHeight >= scroller.scrollHeight - 4;
      const state = found.size + ':' + scroller.scrollHeight;
      idle = atEnd && state === last ? idle + 1 : 0;
      last = state;
    }
    collect();
    return JSON.stringify(Array.from(found.values()));
    """

    private struct Link: Decodable {
        let href: String
        let title: String
        let cover_url: String?
    }

    private func importPage() {
        guard let source else { return }
        guard isOnSourceSite else {
            inform("Open \(source.name) first", "Return to the source's site and try again.")
            return
        }
        setBusy(true)
        Task { @MainActor [self] in
            defer { setBusy(false) }
            do {
                let result = try await webView.callAsyncJavaScript(Self.collectLinks, arguments: [:], in: nil,
                                                                   contentWorld: .defaultClient)
                let json = (result as? String) ?? "[]"
                let links = try JSONDecoder().decode([Link].self, from: Data(json.utf8))
                    .map { PageLink(href: $0.href, title: $0.title, coverUrl: $0.cover_url) }
                let items = try await core.resolveLinks(sourceId: source.id, links: links)
                guard !items.isEmpty else {
                    inform("No titles found", "Open the page that lists your bookmarks and try again.")
                    return
                }
                let picker = ImportPickerViewController(source: source, items: items)
                picker.onImport = { [weak self] summary in self?.imported(summary) }
                present(UINavigationController(rootViewController: picker), animated: true)
            } catch {
                showError(error, title: "Import failed")
            }
        }
    }

    private func imported(_ summary: ImportSummary) {
        let alert = UIAlertController(
            title: "Import finished",
            message: "Added: \(summary.added). Already in library: \(summary.existing). Lists: \(summary.lists).\nChapters appear after a library update.",
            preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Update library now", style: .default) { _ in
            Task.detached(priority: .utility) { _ = try? await core.updateLibrary() }
        })
        alert.addAction(UIAlertAction(title: "Later", style: .cancel))
        present(alert, animated: true)
    }

    // MARK: Done

    private func finish() {
        let host = webView.url?.host ?? url.host ?? ""
        let roots = [url.host ?? "", host].map { $0.split(separator: ".").suffix(2).joined(separator: ".") }
        webView.configuration.websiteDataStore.httpCookieStore.getAllCookies { [weak self] cookies in
            for c in cookies {
                let domain = c.domain.hasPrefix(".") ? String(c.domain.dropFirst()) : c.domain
                guard roots.contains(where: { !$0.isEmpty && (domain == $0 || domain.hasSuffix("." + $0)) }) else { continue }
                var line = "\(c.name)=\(c.value); Domain=\(c.domain); Path=\(c.path)"
                if c.isSecure { line += "; Secure" }
                try? core.addCookie(url: "https://\(domain)/", cookie: line)
            }
            DispatchQueue.main.async { self?.dismiss(animated: true) }
        }
    }
}

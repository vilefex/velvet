import UIKit
import WebKit

/// The tracker's own sign-in website inside Velvet (a real `WKWebView`, no external browser, no
/// look-alike form). Velvet never reads or stores the password; it only picks up the result of the sign-in:
///
/// * `.oauth` - OAuth services (MyAnimeList, AniList, MangaBaka, Shikimori, Bangumi, Hikka). The page that
///   opens is the service's authorization page. When the service redirects to `velvet://auth/<service>` the
///   web view stops, and the core checks `state`, runs PKCE and exchanges the code for tokens.
/// * `.webSession` - services with no OAuth sign-in for apps (Kitsu, MangaUpdates). The user signs in on the
///   real site; once the site has created its own session, the API token of that session (Kitsu: the OAuth
///   token the web app keeps; MangaUpdates: the JWT session cookie) is handed to the core, which verifies it
///   against the service's API before anything is stored (iOS Keychain).
///
/// Cookies live in the persistent WebKit store, so a returning user does not retype anything; "add another
/// account" uses a throw-away store so a second account can be chosen.
final class TrackerWebLoginViewController: UIViewController, WKNavigationDelegate, WKUIDelegate {
    enum Flow {
        case oauth(callbackScheme: String)
        case webSession
    }

    private let service: TrackerInfo
    private let startURL: URL
    private let flow: Flow
    private let onConnected: (TrackerAccount) -> Void
    private let webView: WKWebView
    private let progress = UIProgressView(progressViewStyle: .bar)
    private let spinner = UIActivityIndicatorView(style: .large)
    private var progressObservation: NSKeyValueObservation?
    private var urlObservation: NSKeyValueObservation?
    private var pollTimer: Timer?
    private var finishing = false
    private var triedSessions = Set<String>()
    private var nextAttempt = Date.distantPast
    private var clearedStaleSession = false

    init(service: TrackerInfo, startURL: URL, flow: Flow, ephemeral: Bool,
         onConnected: @escaping (TrackerAccount) -> Void) {
        self.service = service
        self.startURL = startURL
        self.flow = flow
        self.onConnected = onConnected
        let config = WKWebViewConfiguration()
        config.websiteDataStore = ephemeral ? .nonPersistent() : .default()
        // Present as mobile Safari: some sign-in pages (Cloudflare checks, social logins) refuse bare web views.
        config.applicationNameForUserAgent = "Version/17.0 Mobile/15E148 Safari/604.1"
        webView = WKWebView(frame: .zero, configuration: config)
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    deinit { pollTimer?.invalidate() }

    // MARK: Lifecycle

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem = UIBarButtonItem(image: UIImage(systemName: "arrow.clockwise"),
                                                            primaryAction: UIAction { [weak self] _ in
            self?.webView.reload()
        })
        if case .webSession = flow {
            navigationItem.prompt = "Sign in on the \(service.name) website - Velvet continues automatically"
        }
        title = startURL.host

        webView.navigationDelegate = self
        webView.uiDelegate = self
        webView.allowsBackForwardNavigationGestures = true
        webView.translatesAutoresizingMaskIntoConstraints = false
        progress.translatesAutoresizingMaskIntoConstraints = false
        progress.tintColor = Theme.accent
        spinner.translatesAutoresizingMaskIntoConstraints = false
        spinner.hidesWhenStopped = true
        view.addSubview(webView)
        view.addSubview(progress)
        view.addSubview(spinner)
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            webView.topAnchor.constraint(equalTo: guide.topAnchor),
            webView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            webView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            webView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            progress.topAnchor.constraint(equalTo: guide.topAnchor),
            progress.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            progress.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            spinner.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: view.centerYAnchor),
        ])

        progressObservation = webView.observe(\.estimatedProgress, options: [.new]) { [weak self] web, _ in
            self?.progress.setProgress(Float(web.estimatedProgress), animated: true)
            self?.progress.isHidden = web.estimatedProgress >= 1
        }
        // The title always shows the site that is really loaded, so the user can check where they type.
        urlObservation = webView.observe(\.url, options: [.new]) { [weak self] web, _ in
            if let host = web.url?.host { self?.title = host }
        }
        webView.load(URLRequest(url: startURL))
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        guard case .webSession = flow, pollTimer == nil else { return }
        // Single-page sites change their session without navigating, so the page is also checked periodically.
        pollTimer = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) { [weak self] _ in
            self?.probeSession()
        }
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if isBeingDismissed || navigationController?.isBeingDismissed == true {
            pollTimer?.invalidate()
            pollTimer = nil
        }
    }

    // MARK: Navigation

    func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        guard let url = navigationAction.request.url, let scheme = url.scheme?.lowercased() else {
            decisionHandler(.allow)
            return
        }
        if case .oauth(let callback) = flow, scheme == callback.lowercased() {
            decisionHandler(.cancel)
            completeOAuth(url)
            return
        }
        // Only web content stays in the web view; other schemes (tel:, itms:, other apps) are not opened.
        decisionHandler(["http", "https", "about", "blob", "data"].contains(scheme) ? .allow : .cancel)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        probeSession()
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        showLoadFailure(error)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        showLoadFailure(error)
    }

    private func showLoadFailure(_ error: Error) {
        let ns = error as NSError
        // Redirects that are cancelled on purpose (our own callback) and frame-load interruptions are not errors.
        if ns.domain == NSURLErrorDomain && ns.code == NSURLErrorCancelled { return }
        if ns.domain == "WebKitErrorDomain" && ns.code == 102 { return }
        guard !finishing, presentedViewController == nil else { return }
        let alert = UIAlertController(title: "The page could not be loaded",
                                      message: error.localizedDescription, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Retry", style: .default) { [weak self] _ in
            guard let self else { return }
            if self.webView.url == nil { self.webView.load(URLRequest(url: self.startURL)) } else { self.webView.reload() }
        })
        alert.addAction(UIAlertAction(title: "Close", style: .cancel) { [weak self] _ in self?.dismiss(animated: true) })
        present(alert, animated: true)
    }

    // Links that ask for a new window stay in this web view.
    func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
                 for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
        if navigationAction.targetFrame == nil { webView.load(navigationAction.request) }
        return nil
    }

    func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo,
                 completionHandler: @escaping () -> Void) {
        let alert = UIAlertController(title: webView.url?.host, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler() })
        present(alert, animated: true)
    }

    func webView(_ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo,
                 completionHandler: @escaping (Bool) -> Void) {
        let alert = UIAlertController(title: webView.url?.host, message: message, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel) { _ in completionHandler(false) })
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler(true) })
        present(alert, animated: true)
    }

    // MARK: OAuth

    private func completeOAuth(_ url: URL) {
        guard !finishing else { return }
        finishing = true
        setBusy(true)
        Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let account = try await core.trackerCompleteAuth(service: self.service.id, callbackUrl: url.absoluteString)
                self.finish(account)
            } catch {
                self.finishing = false
                self.setBusy(false)
                // A callback is single-use; the user has to start again.
                self.presentFailure(error, closeAfter: true)
            }
        }
    }

    // MARK: Web session (Kitsu, MangaUpdates)

    private func probeSession() {
        guard case .webSession = flow, !finishing, Date() >= nextAttempt else { return }
        if service.id == "kitsu" {
            webView.evaluateJavaScript(Self.storedTokenScript) { [weak self] result, _ in
                guard let self, !self.finishing else { return }
                if let text = result as? String, let data = text.data(using: .utf8),
                   let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                   let token = obj["access_token"] as? String, !token.isEmpty {
                    var expires: Int64?
                    if let secs = (obj["expires_in"] as? NSNumber)?.int64Value {
                        let created = (obj["created_at"] as? NSNumber)?.int64Value ?? Int64(Date().timeIntervalSince1970)
                        expires = max(60, created + secs - Int64(Date().timeIntervalSince1970))
                    }
                    self.submit(token: token, refresh: obj["refresh_token"] as? String, expiresIn: expires, credible: true)
                } else {
                    self.probeCookies()
                }
            }
        } else {
            probeCookies()
        }
    }

    private func probeCookies() {
        let host = startURL.host ?? ""
        let root = host.split(separator: ".").suffix(2).joined(separator: ".")
        webView.configuration.websiteDataStore.httpCookieStore.getAllCookies { [weak self] cookies in
            guard let self, !self.finishing else { return }
            let mine = cookies.filter {
                let domain = $0.domain.hasPrefix(".") ? String($0.domain.dropFirst()) : $0.domain
                return domain == root || domain.hasSuffix("." + root)
            }
            if let token = Self.sessionTokenCandidates(mine).first(where: { !self.triedSessions.contains($0) }) {
                self.submit(token: token, refresh: nil, expiresIn: nil, credible: token.hasPrefix("eyJ"))
            }
        }
    }

    /// Values of cookies that can be the site's session token: JWT-shaped values first, then cookies whose
    /// name says session / token. Every candidate is verified against the service's API by the core.
    static func sessionTokenCandidates(_ cookies: [HTTPCookie]) -> [String] {
        func decoded(_ c: HTTPCookie) -> String { c.value.removingPercentEncoding ?? c.value }
        func isJWT(_ v: String) -> Bool {
            let parts = v.split(separator: ".", omittingEmptySubsequences: false)
            return parts.count == 3 && v.hasPrefix("eyJ") && parts.allSatisfy { !$0.isEmpty }
        }
        func hinted(_ c: HTTPCookie) -> Bool {
            let n = c.name.lowercased()
            return (n.contains("session") || n.contains("token") || n.contains("auth")) && decoded(c).count >= 20
        }
        let jwt = cookies.filter { isJWT(decoded($0)) }.sorted { $0.name.lowercased().contains("session") && !$1.name.lowercased().contains("session") }
        let other = cookies.filter { !isJWT(decoded($0)) && hinted($0) }
        var seen = Set<String>()
        return (jwt + other).map(decoded).filter { seen.insert($0).inserted }
    }

    private func submit(token: String, refresh: String?, expiresIn: Int64?, credible: Bool) {
        guard !finishing, triedSessions.insert(token).inserted else { return }
        finishing = true
        setBusy(true)
        Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let account = try await core.trackerCompleteWebSession(service: self.service.id, token: token,
                                                                       refreshToken: refresh, expiresIn: expiresIn)
                self.finish(account)
            } catch {
                self.finishing = false
                self.setBusy(false)
                if let e = error as? VelvetError, case .Auth = e {
                    // Not a (valid) session yet, or the site still holds an old one that the service revoked.
                    // A rejected token that really looks like a session (JWT / stored OAuth token) means the
                    // latter: wipe the site's data once and show its login again.
                    if credible { self.resetStaleSession() }
                } else {
                    self.triedSessions.remove(token)
                    self.nextAttempt = Date().addingTimeInterval(15)
                    self.presentFailure(error, closeAfter: false)
                }
            }
        }
    }

    /// A token the service rejects was found on the first look at the page: the saved web session is stale.
    private func resetStaleSession() {
        guard !clearedStaleSession else { return }
        clearedStaleSession = true
        let store = webView.configuration.websiteDataStore
        let root = (startURL.host ?? "").split(separator: ".").suffix(2).joined(separator: ".")
        store.fetchDataRecords(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes()) { [weak self] records in
            let mine = records.filter { $0.displayName.contains(root) }
            store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), for: mine) {
                guard let self else { return }
                self.triedSessions.removeAll()
                self.webView.load(URLRequest(url: self.startURL))
            }
        }
    }

    /// Looks for the OAuth session the Kitsu web app keeps in the page's storage (Ember Simple Auth keeps it
    /// as JSON under `ember_simple_auth-session`; other layouts are found by searching for `access_token`).
    private static let storedTokenScript = """
    (function () {
      function walk(o, depth) {
        if (!o || typeof o !== 'object' || depth > 6) return null;
        var at = o.access_token || o.accessToken;
        if (typeof at === 'string' && at.length > 10) {
          var rt = o.refresh_token || o.refreshToken;
          var ex = o.expires_in !== undefined ? o.expires_in : o.expiresIn;
          var ca = o.created_at !== undefined ? o.created_at : o.createdAt;
          return { access_token: at, refresh_token: typeof rt === 'string' ? rt : null,
                   expires_in: typeof ex === 'number' ? ex : null, created_at: typeof ca === 'number' ? ca : null };
        }
        for (var k in o) { var r = walk(o[k], depth + 1); if (r) return r; }
        return null;
      }
      function scan(store) {
        try {
          for (var i = 0; i < store.length; i++) {
            var raw = store.getItem(store.key(i));
            if (!raw) continue;
            var parsed = null;
            try { parsed = JSON.parse(raw); } catch (e) { continue; }
            var found = walk(parsed, 0);
            if (found) return found;
          }
        } catch (e) {}
        return null;
      }
      return JSON.stringify(scan(window.localStorage) || scan(window.sessionStorage));
    })();
    """

    // MARK: Finishing

    private func finish(_ account: TrackerAccount) {
        pollTimer?.invalidate()
        pollTimer = nil
        let done = onConnected
        dismiss(animated: true) { done(account) }
    }

    private func setBusy(_ busy: Bool) {
        busy ? spinner.startAnimating() : spinner.stopAnimating()
        webView.alpha = busy ? 0.4 : 1
        webView.isUserInteractionEnabled = !busy
    }

    private func presentFailure(_ error: Error, closeAfter: Bool) {
        guard presentedViewController == nil else { return }
        let alert = UIAlertController(title: "Sign-in failed", message: error.localizedDescriptionForUser, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: closeAfter ? "Close" : "OK", style: .default) { [weak self] _ in
            if closeAfter { self?.dismiss(animated: true) }
        })
        present(alert, animated: true)
    }
}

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
///   against the service's API before anything is stored (iOS Keychain). Hikka (the site's `auth` cookie) and
///   MangaBaka (a personal access token that the signed-in site session creates) use this flow too when the
///   build has no OAuth application for them.
/// * `.provision` - AniList and MyAnimeList without an OAuth application in the build. The user signs in on the
///   real site; Velvet then registers an application for that account (AniList: the site's own client API;
///   MyAnimeList: the API settings form is pre-filled, the user only presses Submit), reads its public client ID
///   and hands it to the core. `onProvisioned` then starts the regular OAuth sign-in.
///
/// Cookies live in the persistent WebKit store, so a returning user does not retype anything; "add another
/// account" uses a throw-away store so a second account can be chosen.
final class TrackerWebLoginViewController: UIViewController, WKNavigationDelegate, WKUIDelegate {
    enum Flow {
        case oauth(callbackScheme: String)
        case webSession
        case provision
    }

    /// Called after the application was registered (`.provision`).
    var onProvisioned: (() -> Void)?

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
    private var probing = false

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
        switch flow {
        case .webSession:
            navigationItem.prompt = "Sign in on the \(service.name) website - Velvet continues automatically"
        case .provision:
            navigationItem.prompt = service.id == "myanimelist"
                ? "Sign in, then press Submit on the form - Velvet fills it in and continues"
                : "Sign in once - Velvet then sets up its \(service.name) connection automatically"
        case .oauth:
            break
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
            webView.bottomAnchor.constraint(equalTo: guide.bottomAnchor),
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
        guard pollsSite, pollTimer == nil else { return }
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

    /// Flows that watch the website (periodically, single-page sites change without navigating).
    private var pollsSite: Bool {
        if case .oauth = flow { return false }
        return true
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
        guard pollsSite, !finishing, Date() >= nextAttempt else { return }
        if case .provision = flow {
            probeProvisioning()
            return
        }
        if service.id == "mangabaka" {
            mintMangaBakaToken()
        } else if service.id == "kitsu" {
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


    // MARK: MangaBaka (personal access token)

    /// MangaBaka's API takes personal access tokens (`mb-...`) in `x-api-key`; the website creates them for a
    /// signed-in user (Settings → API tokens). Velvet asks the site to create one with the session the user just
    /// created - the same request the site's own settings page sends - and verifies it with the core.
    private func mintMangaBakaToken() {
        guard !probing, let host = webView.url?.host, host.hasSuffix("mangabaka.org") else { return }
        probing = true
        webView.callAsyncJavaScript(Self.mangaBakaTokenScript, arguments: [:], in: nil, in: .page) { [weak self] result in
            guard let self else { return }
            self.probing = false
            guard !self.finishing else { return }
            if case .success(let value) = result, let token = value as? String, token.hasPrefix("mb-") {
                self.nextAttempt = Date().addingTimeInterval(20)
                self.submit(token: token, refresh: nil, expiresIn: nil, credible: false)
            }
        }
    }

    /// Returns a fresh personal access token of the signed-in user, `null` while nobody is signed in. Older
    /// "Velvet" tokens are removed first (an account may hold only a few).
    private static let mangaBakaTokenScript = """
    try {
      const call = async (path, init) => {
        const r = await fetch(path, Object.assign({ credentials: 'include', headers: { 'Content-Type': 'application/json' } }, init || {}));
        let body = null;
        try { body = await r.json(); } catch (e) {}
        return { ok: r.ok, body: body };
      };
      const session = await call('/auth/get-session');
      if (!session.ok || !session.body || !session.body.user) return null;
      const listed = await call('/auth/api-key/list');
      const items = Array.isArray(listed.body) ? listed.body : ((listed.body && (listed.body.apiKeys || listed.body.keys)) || []);
      for (const k of items) {
        if (k && k.id && typeof k.name === 'string' && k.name.indexOf('Velvet') === 0) {
          await call('/auth/api-key/delete', { method: 'POST', body: JSON.stringify({ keyId: k.id }) });
        }
      }
      const made = await call('/auth/api-key/create', { method: 'POST', body: JSON.stringify({ name: 'Velvet', prefix: 'mb-' }) });
      return (made.ok && made.body && typeof made.body.key === 'string') ? made.body.key : null;
    } catch (e) { return null; }
    """

    // MARK: Provisioning (AniList, MyAnimeList)

    private func probeProvisioning() {
        guard !probing, let host = webView.url?.host else { return }
        let script: String
        switch service.id {
        case "anilist" where host.hasSuffix("anilist.co"): script = Self.aniListClientScript
        case "myanimelist" where host.hasSuffix("myanimelist.net"): script = Self.myAnimeListClientScript
        default: return
        }
        probing = true
        webView.callAsyncJavaScript(script, arguments: [:], in: nil, in: .page) { [weak self] result in
            guard let self else { return }
            self.probing = false
            guard !self.finishing, case .success(let value) = result,
                  let text = value as? String, let data = text.data(using: .utf8),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
            if let id = obj["client_id"] as? String, !id.isEmpty {
                self.storeClient(id)
            } else if let next = obj["goto"] as? String, let url = URL(string: next), url.host == self.webView.url?.host,
                      self.webView.url?.absoluteString != next {
                self.webView.load(URLRequest(url: url))
            } else if service.id == "anilist" {
                self.nextAttempt = Date().addingTimeInterval(4)
            }
        }
    }

    private func storeClient(_ id: String) {
        guard !finishing else { return }
        finishing = true
        setBusy(true)
        do {
            try core.trackerProvisionClient(service: service.id, clientId: id)
            pollTimer?.invalidate()
            pollTimer = nil
            let done = onProvisioned
            dismiss(animated: true) { done?() }
        } catch {
            finishing = false
            setBusy(false)
            nextAttempt = Date().addingTimeInterval(15)
            presentFailure(error, closeAfter: false)
        }
    }

    /// AniList keeps the user's API clients behind its own REST endpoint (Settings → Developer). Finds the
    /// "Velvet" client of the signed-in user or creates it, and returns its ID.
    private static let aniListClientScript = """
    try {
      const redirect = 'velvet://auth/anilist';
      const headers = { 'Accept': 'application/json', 'x-csrf-token': window.al_token };
      const list = async () => {
        const r = await fetch('/api/v2/oauth/clients', { credentials: 'include', headers: headers });
        if (!r.ok) return null;
        try { return await r.json(); } catch (e) { return null; }
      };
      const find = (items) => Array.isArray(items) ? items.find(c => c && c.name === 'Velvet' && c.redirect === redirect) : null;
      let mine = find(await list());
      if (!mine) {
        await fetch('/api/v2/oauth/clients', {
          method: 'POST', credentials: 'include',
          headers: Object.assign({ 'Content-Type': 'application/x-www-form-urlencoded' }, headers),
          body: new URLSearchParams({ name: 'Velvet', redirect: redirect }).toString()
        });
        mine = find(await list());
      }
      return JSON.stringify({ client_id: (mine && mine.id !== undefined && mine.id !== null) ? String(mine.id) : null });
    } catch (e) { return JSON.stringify({}); }
    """

    /// MyAnimeList: finds the client ID of the "Velvet" application on the API settings pages; when there is none
    /// it opens the "create" form and pre-fills it (App Type "other" = public client with PKCE). The user presses
    /// Submit, the next pass reads the new client ID.
    private static let myAnimeListClientScript = """
    try {
      const redirect = 'velvet://auth/myanimelist';
      const path = location.pathname;
      if (/^\\/(login|register|forgot_password)/.test(path)) return JSON.stringify({});
      const clientId = (html) => {
        if (html.indexOf(redirect) < 0 && html.indexOf('Velvet') < 0) return null;
        const at = html.search(/client\\s*id/i);
        if (at < 0) return null;
        const m = html.slice(at, at + 600).match(/[0-9a-f]{32}/i);
        return m ? m[0] : null;
      };
      const text = (el) => (el.innerText || el.textContent || '');
      if (path.indexOf('/apiconfig/create') === 0) {
        if (window.__velvetFilled) return JSON.stringify({});
        window.__velvetFilled = true;
        const form = document.querySelector('form[action*="apiconfig"]') || document.querySelector('form');
        if (!form) return JSON.stringify({});
        const fire = (el) => { el.dispatchEvent(new Event('input', { bubbles: true })); el.dispatchEvent(new Event('change', { bubbles: true })); };
        const pick = (select, re) => {
          for (const o of select.options) { if (re.test(o.value) || re.test(o.text)) { select.value = o.value; fire(select); return true; } }
          return false;
        };
        for (const el of form.querySelectorAll('input, select, textarea')) {
          const key = ((el.name || '') + ' ' + (el.id || '')).toLowerCase();
          if (['hidden', 'submit', 'button', 'file'].indexOf(el.type) >= 0) continue;
          if (el.tagName === 'SELECT') {
            if (/type/.test(key)) pick(el, /^other$/i);
            else if (/commercial|purpose|usage|use/.test(key)) pick(el, /non.?commercial|hobby|personal|not.?commercial/i);
            continue;
          }
          if (el.type === 'checkbox') { if (/agree|terms|accept|policy/.test(key)) { el.checked = true; fire(el); } continue; }
          if (el.type === 'radio') {
            const label = ((el.value || '') + ' ' + (el.parentElement ? text(el.parentElement) : '')).toLowerCase();
            if (/type/.test(key) && /(^|\\s)other(\\s|$)/.test(label)) { el.checked = true; fire(el); }
            if (/commercial/.test(key) && /(^| )(no|non|0|hobby|personal)/.test(label.trim())) { el.checked = true; fire(el); }
            continue;
          }
          if (el.value) continue;
          let v = null;
          if (/redirect/.test(key)) v = redirect;
          else if (/home|url|site/.test(key)) v = 'https://github.com/vilefex/velvet';
          else if (/desc|about|summary/.test(key)) v = 'Velvet is a manga reader that syncs reading progress to MyAnimeList.';
          else if (/org|company/.test(key)) v = 'Velvet';
          else if (/purpose/.test(key)) v = 'Personal manga tracking';
          else if (/name/.test(key)) v = 'Velvet';
          if (v !== null) { el.value = v; fire(el); }
        }
        return JSON.stringify({});
      }
      if (path.indexOf('/apiconfig') === 0) {
        let id = clientId(text(document.body));
        if (id) return JSON.stringify({ client_id: id });
        const seen = {};
        const links = Array.from(document.querySelectorAll('a[href*="/apiconfig/"]'))
          .map(a => a.href).filter(h => !/create|delete|logout/.test(h) && !seen[h] && (seen[h] = true)).slice(0, 8);
        for (const href of links) {
          const r = await fetch(href, { credentials: 'include' });
          if (!r.ok) continue;
          id = clientId(await r.text());
          if (id) return JSON.stringify({ client_id: id });
        }
        if (path === '/apiconfig' || path === '/apiconfig/') return JSON.stringify({ goto: location.origin + '/apiconfig/create' });
        return JSON.stringify({});
      }
      return JSON.stringify({ goto: location.origin + '/apiconfig' });
    } catch (e) { return JSON.stringify({}); }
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

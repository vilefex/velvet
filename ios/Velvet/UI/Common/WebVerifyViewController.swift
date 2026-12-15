import UIKit
import WebKit

/// Minimal in-app browser used to pass a site's anti-bot check (Cloudflare, DDoS-Guard, Anubis, DLE guard).
/// On "Done" the cookies it collected are handed to the Rust HTTP client, which then sends them with every
/// request the extensions make. It uses the same `User-Agent` as the core, because clearance cookies are
/// bound to it.
final class WebVerifyViewController: UIViewController {
    private let url: URL
    private let webView: WKWebView

    init(url: URL) {
        self.url = url
        let web = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
        web.customUserAgent = core.userAgent()
        self.webView = web
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        title = url.host
        webView.frame = view.bounds
        webView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(webView)
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Done", primaryAction: UIAction { [weak self] _ in
            self?.finish()
        })
        webView.load(URLRequest(url: url))
    }

    private func finish() {
        let host = url.host ?? ""
        let root = host.split(separator: ".").suffix(2).joined(separator: ".")
        webView.configuration.websiteDataStore.httpCookieStore.getAllCookies { [weak self] cookies in
            for c in cookies {
                let domain = c.domain.hasPrefix(".") ? String(c.domain.dropFirst()) : c.domain
                guard domain.hasSuffix(root) || host.hasSuffix(domain) else { continue }
                var line = "\(c.name)=\(c.value); Domain=\(c.domain); Path=\(c.path)"
                if c.isSecure { line += "; Secure" }
                try? core.addCookie(url: "https://\(domain)/", cookie: line)
            }
            DispatchQueue.main.async { self?.dismiss(animated: true) }
        }
    }
}

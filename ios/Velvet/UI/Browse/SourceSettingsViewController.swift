import UIKit
import WebKit

/// The gear of a source: which domain to use, the in-app browser and the site account.
final class SourceSettingsViewController: UITableViewController {
    private enum Row {
        case domain(String), customDomain
        case browser
        case status, signIn, importAccount, importPage, signOut
    }

    private let sourceID: String
    private var source: SourceInfo
    private var sections: [(title: String, footer: String?, rows: [Row])] = []

    init(source: SourceInfo) {
        self.source = source
        self.sourceID = source.id
        super.init(style: .insetGrouped)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = source.name
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
    }

    // MARK: Data

    private static func host(of url: String) -> String { URL(string: url)?.host ?? url }

    private var currentDomain: String { Self.host(of: source.baseUrl) }

    private var presetDomains: [String] {
        var list = [Self.host(of: source.defaultBaseUrl)]
        for domain in source.domains where !list.contains(domain) { list.append(domain) }
        return list
    }

    private var accountName: String? { core.setting(key: "account.\(sourceID)") }

    private func reload() {
        source = core.sources().first { $0.id == sourceID } ?? source
        sections = []
        if source.kind != "declarative" {
            sections.append((
                "Domain",
                "Used for this source only. A mirror needs its own sign-in. Only enter domains you trust: you type your password there.",
                presetDomains.map { Row.domain($0) } + [.customDomain]))
        }
        sections.append(("Browser", "Opens \(currentDomain) in the built-in browser.", [.browser]))
        sections.append((
            "Account",
            "Register or sign in on the site, then import your lists. Lists become library categories.",
            [.status, .signIn, .importAccount, .importPage, .signOut]))
        tableView.reloadData()
    }

    // MARK: Table

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }
    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { sections[section].rows.count }
    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? { sections[section].title }
    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? { sections[section].footer }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        var config = UIListContentConfiguration.valueCell()
        cell.accessoryType = .none
        cell.selectionStyle = .default

        func action(_ text: String, _ symbol: String, _ color: UIColor = Theme.accent) {
            config.text = text
            config.image = UIImage(systemName: symbol)
            config.imageProperties.tintColor = color
            config.textProperties.color = color
        }

        switch sections[indexPath.section].rows[indexPath.row] {
        case .domain(let domain):
            config.text = domain
            cell.accessoryType = domain == currentDomain ? .checkmark : .none
        case .customDomain:
            let custom = !presetDomains.contains(currentDomain)
            config.text = "Custom domain…"
            config.secondaryText = custom ? currentDomain : nil
            cell.accessoryType = custom ? .checkmark : .none
        case .browser:
            action("Open browser", "safari")
        case .status:
            config.text = "\(source.name) account"
            config.secondaryText = accountName ?? "Not imported yet"
            config.image = SourceIcons.image(for: source)
            config.imageProperties.maximumSize = CGSize(width: 24, height: 24)
            config.imageProperties.cornerRadius = 5
            cell.selectionStyle = .none
        case .signIn:
            action("Sign in / Register", "person.crop.circle.badge.plus")
        case .importAccount:
            action("Import lists from account", "square.and.arrow.down")
        case .importPage:
            action("Import from a bookmarks page", "list.bullet.rectangle")
        case .signOut:
            action("Sign out", "rectangle.portrait.and.arrow.right", .systemRed)
        }
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        switch sections[indexPath.section].rows[indexPath.row] {
        case .domain(let domain): use(domain: domain)
        case .customDomain: promptDomain()
        case .browser, .signIn: openBrowser(.browse)
        case .importAccount: openBrowser(.account)
        case .importPage: openBrowser(.pageHint)
        case .signOut: confirmSignOut()
        case .status: break
        }
    }

    // MARK: Actions

    private func use(domain: String?) {
        do {
            try core.setSourceDomain(sourceId: sourceID, domain: domain)
            reload()
        } catch {
            showError(error, title: "Domain not changed")
        }
    }

    private func promptDomain() {
        let alert = UIAlertController(title: "Custom domain", message: "For example \(currentDomain). Leave empty for the default.",
                                      preferredStyle: .alert)
        alert.addTextField { [currentDomain] field in
            field.text = currentDomain
            field.placeholder = "example.com"
            field.keyboardType = .URL
            field.autocapitalizationType = .none
            field.autocorrectionType = .no
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "OK", style: .default) { [weak self] _ in
            self?.use(domain: alert.textFields?.first?.text)
        })
        present(alert, animated: true)
    }

    private func openBrowser(_ start: WebVerifyViewController.Start) {
        guard let url = URL(string: source.baseUrl + "/") else { return }
        let browser = WebVerifyViewController(url: url, source: source, start: start)
        let nav = UINavigationController(rootViewController: browser)
        nav.modalPresentationStyle = .fullScreen
        present(nav, animated: true)
    }

    private func confirmSignOut() {
        let alert = UIAlertController(title: "Sign out of \(source.name)?",
                                      message: "Removes the site's cookies and data from the built-in browser. Your library stays.",
                                      preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Sign out", style: .destructive) { [weak self] _ in self?.signOut() })
        present(alert, animated: true)
    }

    private func signOut() {
        let hosts = presetDomains + [currentDomain]
        func belongs(_ domain: String) -> Bool {
            let d = domain.hasPrefix(".") ? String(domain.dropFirst()) : domain
            return hosts.contains { $0 == d || $0.hasSuffix("." + d) || d.hasSuffix("." + $0) }
        }
        let store = WKWebsiteDataStore.default()
        let types = WKWebsiteDataStore.allWebsiteDataTypes()
        Task { @MainActor [self] in
            // the core's HTTP client got copies of the cookies: expire those too
            for c in await store.httpCookieStore.allCookies() where belongs(c.domain) {
                let domain = c.domain.hasPrefix(".") ? String(c.domain.dropFirst()) : c.domain
                try? core.addCookie(url: "https://\(domain)/",
                                    cookie: "\(c.name)=; Domain=\(c.domain); Path=\(c.path); Max-Age=0")
            }
            let records = await store.dataRecords(ofTypes: types).filter { belongs($0.displayName) }
            await store.removeData(ofTypes: types, for: records)
            try? core.setSetting(key: "account.\(sourceID)", value: nil)
            reload()
        }
    }
}

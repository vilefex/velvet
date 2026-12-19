import AuthenticationServices
import UIKit

private func serviceName(_ id: String) -> String {
    (try? core.trackerServices())?.first { $0.id == id }?.name ?? id
}

private extension TrackStatus {
    var title: String {
        switch self {
        case .reading: return "Reading"
        case .completed: return "Completed"
        case .onHold: return "On hold"
        case .dropped: return "Dropped"
        case .planToRead: return "Plan to read"
        case .rereading: return "Re-reading"
        }
    }
    static let all: [TrackStatus] = [.reading, .completed, .onHold, .dropped, .planToRead, .rereading]
}

// MARK: - Accounts

/// More → Tracking: sign in to services (several accounts each), configure OAuth clients.
final class TrackingSettingsViewController: UITableViewController, ASWebAuthenticationPresentationContextProviding {
    private var services: [TrackerInfo] = []
    private var authSession: ASWebAuthenticationSession?

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Tracking"
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
    }

    private func reload() {
        services = (try? core.trackerServices()) ?? []
        tableView.reloadData()
    }

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        view.window ?? ASPresentationAnchor()
    }

    // MARK: Table

    override func numberOfSections(in tableView: UITableView) -> Int { services.count }
    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? { services[section].name }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        let s = services[section]
        guard s.needsClientId else { return nil }
        return s.clientConfigured ? "Redirect URI: \(s.redirectUri)"
            : "Register an application on \(s.name) with the redirect URI \(s.redirectUri) and enter its ID under “Application”."
    }

    private func rowCount(_ s: TrackerInfo) -> Int { s.accounts.count + 1 + (s.needsClientId ? 1 : 0) }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { rowCount(services[section]) }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        let s = services[indexPath.section]
        var config = UIListContentConfiguration.valueCell()
        cell.accessoryType = .disclosureIndicator
        if indexPath.row < s.accounts.count {
            let a = s.accounts[indexPath.row]
            config.text = a.username.isEmpty ? a.userId : a.username
            config.secondaryText = a.needsReauth ? "Sign in again" : (a.autoSync ? "Auto-sync on" : "Auto-sync off")
            config.secondaryTextProperties.color = a.needsReauth ? .systemRed : .secondaryLabel
            config.image = UIImage(systemName: "person.crop.circle")
        } else if indexPath.row == s.accounts.count {
            config.text = s.accounts.isEmpty ? "Sign in" : "Add another account"
            config.image = UIImage(systemName: "plus.circle")
            config.textProperties.color = Theme.accent
        } else {
            config.text = "Application"
            config.secondaryText = s.clientConfigured ? "Configured" : "Not configured"
            config.image = UIImage(systemName: "key")
        }
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let s = services[indexPath.section]
        if indexPath.row < s.accounts.count {
            accountActions(s.accounts[indexPath.row], service: s, from: tableView.cellForRow(at: indexPath))
        } else if indexPath.row == s.accounts.count {
            signIn(s)
        } else {
            editClient(s)
        }
    }

    // MARK: Account actions

    private func accountActions(_ a: TrackerAccount, service: TrackerInfo, from source: UIView?) {
        let sheet = UIAlertController(title: service.name, message: a.username, preferredStyle: .actionSheet)
        if a.needsReauth { sheet.addAction(UIAlertAction(title: "Sign in again", style: .default) { [weak self] _ in self?.signIn(service) }) }
        sheet.addAction(UIAlertAction(title: a.autoSync ? "Turn auto-sync off" : "Turn auto-sync on", style: .default) { [weak self] _ in
            do { try core.trackerSetAutoSync(accountId: a.id, enabled: !a.autoSync) } catch { self?.showError(error) }
            self?.reload()
        })
        sheet.addAction(UIAlertAction(title: "Link library automatically", style: .default) { [weak self] _ in self?.autoLink(a) })
        sheet.addAction(UIAlertAction(title: "Remove account", style: .destructive) { [weak self] _ in
            do { try core.trackerRemoveAccount(accountId: a.id) } catch { self?.showError(error) }
            self?.reload()
        })
        sheet.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        sheet.popoverPresentationController?.sourceView = source ?? view
        present(sheet, animated: true)
    }

    private func autoLink(_ a: TrackerAccount) {
        Task { @MainActor [self] in
            do {
                let r = try await core.trackAutoLink(accountId: a.id)
                alert("Library linked", "\(r.linked) titles linked (existing progress imported), \(r.unmatched) without an exact title match, \(r.failed) failed.")
            } catch { showError(error) }
        }
    }

    private func alert(_ title: String, _ message: String) {
        let a = UIAlertController(title: title, message: message, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "OK", style: .default))
        present(a, animated: true)
    }

    // MARK: Sign-in

    private func signIn(_ s: TrackerInfo) {
        if s.needsClientId && !s.clientConfigured { editClient(s, thenSignIn: true); return }
        switch s.auth {
        case .password:
            passwordLogin(s)
        case .oAuthCode, .oAuthImplicit, .reference:
            browserLogin(s)
        }
    }

    private func browserLogin(_ s: TrackerInfo) {
        do {
            let request = try core.trackerBeginAuth(service: s.id)
            guard let url = URL(string: request.url) else { return }
            let session = ASWebAuthenticationSession(url: url, callbackURLScheme: request.callbackScheme) { [weak self] callback, error in
                guard let self else { return }
                if let error = error as? ASWebAuthenticationSessionError, error.code == .canceledLogin { return }
                if let error { self.showError(error, title: "Sign-in failed"); return }
                guard let callback else { return }
                Task { @MainActor in
                    do {
                        _ = try await core.trackerCompleteAuth(service: s.id, callbackUrl: callback.absoluteString)
                        self.reload()
                    } catch { self.showError(error, title: "Sign-in failed") }
                }
            }
            session.presentationContextProvider = self
            session.prefersEphemeralWebBrowserSession = false
            authSession = session
            session.start()
        } catch { showError(error, title: "Cannot sign in") }
    }

    private func passwordLogin(_ s: TrackerInfo) {
        let alert = UIAlertController(title: "Sign in to \(s.name)", message: "The password is only sent to \(s.name) and is not stored; the session token goes to the Keychain.", preferredStyle: .alert)
        alert.addTextField { $0.placeholder = "Username or e-mail"; $0.autocapitalizationType = .none; $0.autocorrectionType = .no }
        alert.addTextField { $0.placeholder = "Password"; $0.isSecureTextEntry = true }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Sign in", style: .default) { [weak self] _ in
            let user = alert.textFields?[0].text ?? "", pass = alert.textFields?[1].text ?? ""
            Task { @MainActor in
                do {
                    _ = try await core.trackerLoginPassword(service: s.id, username: user, password: pass)
                    self?.reload()
                } catch { self?.showError(error, title: "Sign-in failed") }
            }
        })
        present(alert, animated: true)
    }

    private func editClient(_ s: TrackerInfo, thenSignIn: Bool = false) {
        let alert = UIAlertController(
            title: "\(s.name) application",
            message: s.id == "hikka" ? "Client reference and secret of your application on hikka.io. Redirect URI: \(s.redirectUri)"
                : "Client ID\(s.needsClientSecret ? " and secret" : "") of your application on \(s.name). Redirect URI: \(s.redirectUri)",
            preferredStyle: .alert)
        alert.addTextField { $0.placeholder = s.id == "hikka" ? "Client reference" : "Client ID"; $0.autocapitalizationType = .none; $0.autocorrectionType = .no }
        if s.needsClientSecret {
            alert.addTextField { $0.placeholder = "Client secret"; $0.isSecureTextEntry = true; $0.autocapitalizationType = .none }
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Save", style: .default) { [weak self] _ in
            let id = alert.textFields?[0].text ?? ""
            let secret = s.needsClientSecret ? (alert.textFields?[1].text ?? "") : ""
            do { try core.trackerSetClient(service: s.id, clientId: id, clientSecret: secret) } catch { self?.showError(error); return }
            self?.reload()
            if thenSignIn, let fresh = self?.services.first(where: { $0.id == s.id }), fresh.clientConfigured { self?.signIn(fresh) }
        })
        present(alert, animated: true)
    }
}

// MARK: - Per-title tracking

/// Manga detail → Tracking: link the title to entries on the signed-in services, edit status / score, sync.
final class MangaTrackingViewController: UITableViewController {
    private let mangaID: Int64
    private var entries: [TrackEntry] = []
    private var unlinked: [TrackerAccount] = []

    init(mangaID: Int64) {
        self.mangaID = mangaID
        super.init(style: .insetGrouped)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Tracking"
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Accounts", style: .plain, target: self, action: #selector(openAccounts))
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
    }

    @objc private func openAccounts() { navigationController?.pushViewController(TrackingSettingsViewController(), animated: true) }

    private func reload() {
        entries = (try? core.trackEntries(mangaId: mangaID)) ?? []
        let linked = Set(entries.map { $0.accountId })
        unlinked = ((try? core.trackerAccounts(service: nil)) ?? []).filter { !linked.contains($0.id) && !$0.needsReauth }
        tableView.reloadData()
    }

    override func numberOfSections(in tableView: UITableView) -> Int { 2 }
    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        section == 0 ? (entries.isEmpty ? nil : "Linked") : (unlinked.isEmpty ? nil : "Add tracker")
    }
    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        guard section == 1, entries.isEmpty, unlinked.isEmpty else { return nil }
        return "Sign in to a tracking service first (Accounts)."
    }
    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { section == 0 ? entries.count : unlinked.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        var config = UIListContentConfiguration.subtitleCell()
        if indexPath.section == 0 {
            let e = entries[indexPath.row]
            config.text = "\(serviceName(e.service)) · \(e.title)"
            var parts = [e.status.title, "ch. \(Formatters.chapterNumber(e.progress))" + (e.totalChapters > 0 ? "/\(e.totalChapters)" : "")]
            if e.score > 0 { parts.append("★ \(Formatters.chapterNumber(e.score))") }
            parts.append(e.dirty ? "waiting to sync" : (e.lastSynced > 0 ? "synced \(Formatters.relativeDate(millis: e.lastSynced * 1000))" : "not synced"))
            config.secondaryText = parts.joined(separator: " · ")
            config.secondaryTextProperties.color = e.dirty ? .systemOrange : .secondaryLabel
            cell.accessoryType = .disclosureIndicator
        } else {
            let a = unlinked[indexPath.row]
            config.text = "\(serviceName(a.service)) · \(a.username)"
            config.secondaryText = "Search and link"
            config.image = UIImage(systemName: "plus.circle")
            cell.accessoryType = .none
        }
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        if indexPath.section == 1 {
            let search = TrackerSearchViewController(mangaID: mangaID, account: unlinked[indexPath.row])
            search.onLinked = { [weak self] report in self?.reload(); self?.showReport(report) }
            navigationController?.pushViewController(search, animated: true)
        } else {
            entryActions(entries[indexPath.row], from: tableView.cellForRow(at: indexPath))
        }
    }

    private func entryActions(_ e: TrackEntry, from source: UIView?) {
        let sheet = UIAlertController(title: e.title, message: serviceName(e.service), preferredStyle: .actionSheet)
        sheet.addAction(UIAlertAction(title: "Sync now", style: .default) { [weak self] _ in
            self?.run { try await core.trackSync(entryId: e.id) }
        })
        sheet.addAction(UIAlertAction(title: "Status: \(e.status.title)", style: .default) { [weak self] _ in self?.pickStatus(e) })
        sheet.addAction(UIAlertAction(title: "Score: \(e.score > 0 ? Formatters.chapterNumber(e.score) : "none")", style: .default) { [weak self] _ in self?.pickScore(e) })
        sheet.addAction(UIAlertAction(title: "Set chapters read…", style: .default) { [weak self] _ in self?.pickProgress(e) })
        if let url = e.remoteUrl.flatMap(URL.init(string:)) {
            sheet.addAction(UIAlertAction(title: "Open on website", style: .default) { _ in UIApplication.shared.open(url) })
        }
        sheet.addAction(UIAlertAction(title: "Unlink", style: .destructive) { [weak self] _ in
            do { try core.trackUnbind(entryId: e.id) } catch { self?.showError(error) }
            self?.reload()
        })
        sheet.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        sheet.popoverPresentationController?.sourceView = source ?? view
        present(sheet, animated: true)
    }

    private func pickStatus(_ e: TrackEntry) {
        let sheet = UIAlertController(title: "Status", message: nil, preferredStyle: .actionSheet)
        for s in TrackStatus.all {
            sheet.addAction(UIAlertAction(title: s.title, style: .default) { [weak self] _ in
                self?.run { try await core.trackUpdate(entryId: e.id, update: TrackUpdate(status: s, score: nil, progress: nil)) }
            })
        }
        sheet.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        sheet.popoverPresentationController?.sourceView = view
        present(sheet, animated: true)
    }

    private func pickScore(_ e: TrackEntry) {
        let sheet = UIAlertController(title: "Score", message: nil, preferredStyle: .actionSheet)
        for score in stride(from: 10, through: 0, by: -1) {
            sheet.addAction(UIAlertAction(title: score == 0 ? "No score" : "\(score)", style: .default) { [weak self] _ in
                self?.run { try await core.trackUpdate(entryId: e.id, update: TrackUpdate(status: nil, score: Double(score), progress: nil)) }
            })
        }
        sheet.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        sheet.popoverPresentationController?.sourceView = view
        present(sheet, animated: true)
    }

    private func pickProgress(_ e: TrackEntry) {
        let alert = UIAlertController(title: "Chapters read", message: "Marks chapters up to this number as read. Progress is never lowered.", preferredStyle: .alert)
        alert.addTextField { $0.keyboardType = .numberPad; $0.text = Formatters.chapterNumber(e.progress) }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Save", style: .default) { [weak self] _ in
            guard let n = Double(alert.textFields?.first?.text ?? "") else { return }
            self?.run { try await core.trackUpdate(entryId: e.id, update: TrackUpdate(status: nil, score: nil, progress: n)) }
        })
        present(alert, animated: true)
    }

    private func run(_ work: @escaping () async throws -> SyncReport) {
        Task { @MainActor [self] in
            do { showReport(try await work()) } catch { showError(error, title: "Sync failed") }
            reload()
        }
    }

    private func showReport(_ r: SyncReport) {
        var lines: [String] = []
        if r.pulledChapters > 0 { lines.append("\(r.pulledChapters) chapters marked as read from the tracker.") }
        if r.pushed { lines.append("Tracker updated.") }
        if !r.conflicts.isEmpty { lines.append("Changed on both sides (\(r.conflicts.joined(separator: ", "))); resolved in favour of \(((core.setting(key: "tracking.conflict_policy") ?? "") == "local") ? "this device" : "the tracker").") }
        guard !lines.isEmpty else { return }
        let alert = UIAlertController(title: serviceName(r.entry.service), message: lines.joined(separator: "\n"), preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }
}

/// Searches a tracker and links the chosen result to the title (importing existing progress).
final class TrackerSearchViewController: UITableViewController, UISearchBarDelegate {
    private let mangaID: Int64
    private let account: TrackerAccount
    private var results: [TrackSearchResult] = []
    private let search = UISearchController(searchResultsController: nil)
    var onLinked: ((SyncReport) -> Void)?

    init(mangaID: Int64, account: TrackerAccount) {
        self.mangaID = mangaID
        self.account = account
        super.init(style: .plain)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = serviceName(account.service)
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        search.searchBar.delegate = self
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.text = (try? core.manga(id: mangaID))?.info.title
        navigationItem.searchController = search
        navigationItem.hidesSearchBarWhenScrolling = false
        runSearch()
    }

    func searchBarSearchButtonClicked(_ searchBar: UISearchBar) { runSearch() }

    private func runSearch() {
        let q = search.searchBar.text ?? ""
        Task { @MainActor [self] in
            do { results = try await core.trackSearch(accountId: account.id, query: q); tableView.reloadData() } catch { showError(error, title: "Search failed") }
        }
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { results.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        let r = results[indexPath.row]
        var config = UIListContentConfiguration.subtitleCell()
        config.text = r.title
        config.secondaryText = [r.publishingStatus, r.totalChapters > 0 ? "\(r.totalChapters) chapters" : nil].compactMap { $0 }.joined(separator: " · ")
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let found = results[indexPath.row]
        Task { @MainActor [self] in
            do {
                let report = try await core.trackBind(mangaId: mangaID, accountId: account.id, found: found)
                navigationController?.popViewController(animated: true)
                onLinked?(report)
            } catch { showError(error, title: "Could not link") }
        }
    }
}

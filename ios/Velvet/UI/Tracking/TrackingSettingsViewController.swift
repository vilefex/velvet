import UIKit

/// More → Tracking: every supported service with its logo and connection state.
/// Tap a service → its own login page opens → after signing in the user lands back here, connected.
final class TrackingSettingsViewController: UITableViewController {
    private var services: [TrackerInfo] = []
    private let signIn = TrackerSignIn()

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Tracking"
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        tableView.rowHeight = 64
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
    }

    private func reload() {
        services = (try? core.trackerServices()) ?? []
        tableView.reloadData()
    }

    // MARK: Table

    override func numberOfSections(in tableView: UITableView) -> Int { 1 }
    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { services.count }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        "Signing in happens on the service’s own website. Velvet never sees your password; it keeps only the access token, in the iOS Keychain, and uses it to follow what you read."
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        let s = services[indexPath.row]
        let brand = TrackerBrand.brand(for: s.id)
        var config = UIListContentConfiguration.subtitleCell()
        config.text = s.name
        config.image = brand.logo()
        config.imageProperties.reservedLayoutSize = CGSize(width: 40, height: 40)
        config.imageProperties.maximumSize = CGSize(width: 40, height: 40)
        config.imageToTextPadding = 14
        config.textProperties.font = .systemFont(ofSize: 17, weight: .semibold)

        let accessory: UIView?
        if s.accounts.contains(where: { $0.needsReauth }) {
            config.secondaryText = "Session expired · tap to sign in again"
            config.secondaryTextProperties.color = .systemRed
            accessory = badge("Reconnect", .systemRed)
        } else if s.accounts.isEmpty {
            config.secondaryText = s.available ? brand.tagline : "Not available in this build"
            config.secondaryTextProperties.color = .secondaryLabel
            accessory = s.available ? badge("Connect", Theme.accent) : nil
        } else {
            let names = s.accounts.map { $0.username.isEmpty ? $0.userId : $0.username }
            config.secondaryText = s.accounts.count == 1 ? "Connected as \(names[0])" : "\(s.accounts.count) accounts · \(names.joined(separator: ", "))"
            config.secondaryTextProperties.color = .systemGreen
            accessory = nil
        }
        cell.contentConfiguration = config
        if let accessory {
            cell.accessoryView = accessory
        } else {
            cell.accessoryView = nil
            cell.accessoryType = s.accounts.isEmpty ? .none : .disclosureIndicator
        }
        return cell
    }

    private func badge(_ text: String, _ color: UIColor) -> UIView {
        let label = UILabel()
        label.text = text
        label.font = .systemFont(ofSize: 14, weight: .semibold)
        label.textColor = color
        label.sizeToFit()
        return label
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let s = services[indexPath.row]
        if s.accounts.isEmpty {
            connect(s)
        } else if s.accounts.contains(where: { $0.needsReauth }) {
            // straight back to the login page; the other accounts stay reachable from the detail screen
            connect(s)
        } else {
            navigationController?.pushViewController(TrackerAccountsViewController(serviceID: s.id), animated: true)
        }
    }

    private func connect(_ s: TrackerInfo) {
        signIn.start(s, from: self) { [weak self] account in
            self?.reload()
            self?.didConnect(account, service: s)
        }
    }

    /// After a sign-in the library is matched against the account (exact titles only) and existing
    /// progress is imported, so tracking works without further taps.
    private func didConnect(_ account: TrackerAccount, service: TrackerInfo) {
        let name = account.username.isEmpty ? service.name : account.username
        navigationItem.prompt = "Connected to \(service.name) as \(name)"
        Task { @MainActor [weak self] in
            if let r = try? await core.trackAutoLink(accountId: account.id), r.linked > 0 {
                self?.navigationItem.prompt = "Connected · \(r.linked) titles linked, progress imported"
            }
            try? await Task.sleep(nanoseconds: 4_000_000_000)
            self?.navigationItem.prompt = nil
            self?.reload()
        }
    }
}

/// Accounts of one service: state, auto-sync, library linking, reconnecting and disconnecting.
final class TrackerAccountsViewController: UITableViewController {
    private let serviceID: String
    private var service: TrackerInfo?
    private let signIn = TrackerSignIn()

    private enum Row { case status(TrackerAccount), reconnect(TrackerAccount), autoSync(TrackerAccount), link(TrackerAccount), disconnect(TrackerAccount), add }

    private var sections: [(header: String?, footer: String?, rows: [Row])] = []

    init(serviceID: String) {
        self.serviceID = serviceID
        super.init(style: .insetGrouped)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = (try? core.trackerServices())?.first { $0.id == serviceID }?.name ?? serviceID
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
    }

    private func reload() {
        service = (try? core.trackerServices())?.first { $0.id == serviceID }
        guard let service else { return }
        title = service.name
        if service.accounts.isEmpty { navigationController?.popViewController(animated: true); return }
        sections = service.accounts.map { a in
            var rows: [Row] = [.status(a)]
            if a.needsReauth { rows.append(.reconnect(a)) }
            rows += [.autoSync(a), .link(a), .disconnect(a)]
            return (a.username.isEmpty ? a.userId : a.username,
                    a.needsReauth ? (a.lastError ?? "The session expired or was revoked.") : nil,
                    rows)
        }
        if service.available {
            sections.append((nil, "Several accounts can be connected; each title is linked to the account you pick.", [.add]))
        }
        tableView.reloadData()
    }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }
    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? { sections[section].header }
    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? { sections[section].footer }
    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { sections[section].rows.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        var config = UIListContentConfiguration.valueCell()
        cell.accessoryView = nil
        cell.accessoryType = .none
        cell.selectionStyle = .default
        switch sections[indexPath.section].rows[indexPath.row] {
        case .status(let a):
            config.text = "Status"
            config.secondaryText = a.needsReauth ? "Signed out" : "Connected"
            config.secondaryTextProperties.color = a.needsReauth ? .systemRed : .systemGreen
            config.image = TrackerBrand.brand(for: serviceID).logo(side: 28)
            cell.selectionStyle = .none
        case .reconnect:
            config.text = "Sign in again"
            config.textProperties.color = Theme.accent
            config.image = UIImage(systemName: "arrow.clockwise")
        case .autoSync(let a):
            config.text = "Sync automatically"
            let toggle = UISwitch()
            toggle.isOn = a.autoSync
            toggle.isEnabled = !a.needsReauth
            toggle.addAction(UIAction { [weak self] action in
                guard let sw = action.sender as? UISwitch else { return }
                do { try core.trackerSetAutoSync(accountId: a.id, enabled: sw.isOn) } catch { self?.showError(error); sw.isOn.toggle() }
            }, for: .valueChanged)
            cell.accessoryView = toggle
            cell.selectionStyle = .none
        case .link(let a):
            config.text = "Link library and import progress"
            config.image = UIImage(systemName: "link")
            if a.needsReauth { config.textProperties.color = .tertiaryLabel }
        case .disconnect:
            config.text = "Disconnect"
            config.textProperties.color = .systemRed
        case .add:
            config.text = "Add another account"
            config.textProperties.color = Theme.accent
            config.image = UIImage(systemName: "plus.circle")
        }
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard let service else { return }
        switch sections[indexPath.section].rows[indexPath.row] {
        case .status, .autoSync: break
        case .reconnect:
            signIn.start(service, from: self) { [weak self] _ in self?.reload() }
        case .add:
            signIn.start(service, from: self, addAnother: true) { [weak self] _ in self?.reload() }
        case .link(let a): autoLink(a)
        case .disconnect(let a): confirmDisconnect(a)
        }
    }

    private func confirmDisconnect(_ a: TrackerAccount) {
        let alert = UIAlertController(
            title: "Disconnect \(a.username.isEmpty ? a.userId : a.username)?",
            message: "Velvet forgets this account and its token and stops syncing. Your list on \(service?.name ?? "the service") is not changed; titles stay linked per account and can be reconnected later.",
            preferredStyle: .actionSheet)
        alert.addAction(UIAlertAction(title: "Disconnect", style: .destructive) { [weak self] _ in
            do { try core.trackerRemoveAccount(accountId: a.id) } catch { self?.showError(error) }
            self?.reload()
        })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.popoverPresentationController?.sourceView = view
        alert.popoverPresentationController?.sourceRect = CGRect(x: view.bounds.midX, y: view.bounds.midY, width: 1, height: 1)
        present(alert, animated: true)
    }

    private func autoLink(_ a: TrackerAccount) {
        if a.needsReauth {
            if let service { signIn.start(service, from: self) { [weak self] _ in self?.reload() } }
            return
        }
        navigationItem.prompt = "Linking your library…"
        Task { @MainActor [self] in
            defer { navigationItem.prompt = nil }
            do {
                let r = try await core.trackAutoLink(accountId: a.id)
                let alert = UIAlertController(
                    title: "Library linked",
                    message: "\(r.linked) titles linked (existing progress imported), \(r.unmatched) without an exact title match, \(r.failed) failed. Link the rest from the title page → Tracking.",
                    preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "OK", style: .default))
                present(alert, animated: true)
            } catch { showError(error) }
            reload()
        }
    }
}

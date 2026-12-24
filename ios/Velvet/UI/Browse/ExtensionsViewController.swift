import UIKit

/// Install extensions from a repository index, a manifest URL, or remove them.
final class ExtensionsViewController: UITableViewController {
    private var installed: [SourceInfo] = []
    private var available: [RepoEntry] = []
    private var status: String?

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Extensions"
        navigationItem.largeTitleDisplayMode = .never
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .add, primaryAction: UIAction { [weak self] _ in self?.addMenu() })
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        refreshControl = UIRefreshControl()
        refreshControl?.addTarget(self, action: #selector(loadRepo), for: .valueChanged)
        reload()
        if !Preferences.repositoryURL.isEmpty { loadRepo() }
    }

    private func reload() {
        installed = core.sources()
        tableView.reloadData()
        for source in installed {
            Task { @MainActor [weak self] in
                if await SourceIcons.load(for: source) { self?.tableView.reloadData() }
            }
        }
    }

    private func addMenu() {
        let alert = UIAlertController(title: "Add", message: nil, preferredStyle: .actionSheet)
        alert.addAction(UIAlertAction(title: "Repository index URL…", style: .default) { [weak self] _ in self?.promptRepo() })
        alert.addAction(UIAlertAction(title: "Extension manifest URL…", style: .default) { [weak self] _ in self?.promptManifest() })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.popoverPresentationController?.barButtonItem = navigationItem.rightBarButtonItem
        present(alert, animated: true)
    }

    private func prompt(title: String, message: String, current: String = "", action: @escaping (String) -> Void) {
        let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
        alert.addTextField { tf in
            tf.text = current
            tf.placeholder = "https://…/index.json"
            tf.keyboardType = .URL
            tf.autocapitalizationType = .none
            tf.autocorrectionType = .no
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "OK", style: .default) { _ in
            action(alert.textFields?.first?.text?.trimmingCharacters(in: .whitespaces) ?? "")
        })
        present(alert, animated: true)
    }

    private func promptRepo() {
        prompt(title: "Repository", message: "URL of a JSON index of extensions.", current: Preferences.repositoryURL) { [weak self] url in
            Preferences.repositoryURL = url
            self?.loadRepo()
        }
    }

    private func promptManifest() {
        prompt(title: "Install extension", message: "URL of an extension manifest.") { [weak self] url in
            self?.install(manifestURL: url)
        }
    }

    @objc private func loadRepo() {
        let url = Preferences.repositoryURL
        guard !url.isEmpty else { refreshControl?.endRefreshing(); return }
        Task { @MainActor [self] in
            defer { refreshControl?.endRefreshing() }
            do {
                available = try await core.fetchExtensionRepo(indexUrl: url)
                status = nil
            } catch {
                available = []
                status = error.localizedDescriptionForUser
            }
            tableView.reloadData()
        }
    }

    private func install(manifestURL: String) {
        Task { @MainActor [self] in
            do {
                _ = try await core.installExtensionFromUrl(manifestUrl: manifestURL)
                reload()
            } catch {
                showError(error, title: "Install failed")
            }
        }
    }

    // MARK: Table

    override func numberOfSections(in tableView: UITableView) -> Int { 2 }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        section == 0 ? "Installed" : "Available"
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        if section == 1 { return status ?? (Preferences.repositoryURL.isEmpty ? "Add a repository with the + button." : nil) }
        return nil
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        section == 0 ? installed.count : available.count
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        var config = UIListContentConfiguration.subtitleCell()
        if indexPath.section == 0 {
            let s = installed[indexPath.row]
            config.text = s.name
            config.secondaryText = "\(s.lang.uppercased()) · \(s.kind) · v\(s.version)"
            config.setSourceIcon(s)
            cell.accessoryView = nil
        } else {
            let e = available[indexPath.row]
            let current = installed.first { $0.id == e.id }
            config.text = e.name
            config.secondaryText = "\(e.lang.uppercased()) · v\(e.version)"
            let button = UIButton(type: .system)
            if let current { config.setSourceIcon(current) }
            button.setTitle(current == nil ? "Install" : (current!.version < e.version ? "Update" : "Reinstall"), for: .normal)
            button.sizeToFit()
            button.addAction(UIAction { [weak self] _ in self?.install(manifestURL: e.manifestUrl) }, for: .touchUpInside)
            cell.accessoryView = button
        }
        cell.contentConfiguration = config
        cell.selectionStyle = .none
        return cell
    }

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        guard indexPath.section == 0 else { return nil }
        let delete = UIContextualAction(style: .destructive, title: "Remove") { [weak self] _, _, done in
            guard let self else { return }
            try? core.removeExtension(id: self.installed[indexPath.row].id)
            self.reload()
            done(true)
        }
        return UISwipeActionsConfiguration(actions: [delete])
    }
}

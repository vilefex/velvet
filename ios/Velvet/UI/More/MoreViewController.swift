import UIKit

final class MoreViewController: UITableViewController {
    private enum Row: CaseIterable {
        case history, categories, tracking, backups, backgroundUpdates, adultContent, mangalibToken, updateLibrary, cancelUpdate, cacheSize, clearCache, about
    }

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "More"
        navigationController?.navigationBar.prefersLargeTitles = true
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        tableView.reloadData()
    }

    private static let mangalibTokenKey = "ru.mangalib.token"

    @objc private func backgroundToggled(_ sender: UISwitch) { BackgroundUpdater.isEnabled = sender.isOn }

    /// Every extension reads this switch (`velvet.adult`) and then also lists / opens 18+ titles.
    @objc private func adultToggled(_ sender: UISwitch) {
        do { try core.setAdultEnabled(enabled: sender.isOn) } catch { showError(error); sender.isOn.toggle() }
    }

    /// SlashLib / HentaiLib titles (shown with 18+ on) can only be read by a logged-in account.
    private func editMangaLibToken() {
        let alert = UIAlertController(
            title: "MangaLib token",
            message: "Needed to read SlashLib / HentaiLib chapters. Log in to mangalib.me in a browser and copy token.access_token from the localStorage entry \"auth\".",
            preferredStyle: .alert)
        alert.addTextField { field in
            field.placeholder = "Access token"
            field.text = core.setting(key: Self.mangalibTokenKey)
            field.autocapitalizationType = .none
            field.autocorrectionType = .no
        }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Save", style: .default) { [weak self] _ in
            let text = alert.textFields?.first?.text?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            do { try core.setSetting(key: Self.mangalibTokenKey, value: text.isEmpty ? nil : text) } catch { self?.showError(error) }
            self?.tableView.reloadData()
        })
        present(alert, animated: true)
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        "18+ content is requested from every source that supports it. Titles you already added are not affected."
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { Row.allCases.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        var config = UIListContentConfiguration.valueCell()
        cell.accessoryType = .none
        cell.accessoryView = nil
        cell.selectionStyle = .default
        switch Row.allCases[indexPath.row] {
        case .categories:
            config.text = "Categories"; config.image = UIImage(systemName: "folder")
            cell.accessoryType = .disclosureIndicator
        case .tracking:
            config.text = "Tracking"; config.image = UIImage(systemName: "arrow.triangle.2.circlepath")
            let accounts = (try? core.trackerAccounts(service: nil)) ?? []
            if accounts.contains(where: { $0.needsReauth }) {
                config.secondaryText = "Sign in again"
                config.secondaryTextProperties.color = .systemRed
            } else {
                config.secondaryText = accounts.isEmpty ? nil : "\(accounts.count) account\(accounts.count == 1 ? "" : "s")"
            }
            cell.accessoryType = .disclosureIndicator
        case .history:
            config.text = "History"; config.image = UIImage(systemName: "clock.arrow.circlepath")
            cell.accessoryType = .disclosureIndicator
        case .backups:
            config.text = "Backups"; config.image = UIImage(systemName: "externaldrive.badge.timemachine")
            cell.accessoryType = .disclosureIndicator
        case .backgroundUpdates:
            config.text = "Update library in background"; config.image = UIImage(systemName: "clock.arrow.2.circlepath")
            let toggle = UISwitch()
            toggle.isOn = BackgroundUpdater.isEnabled
            toggle.addTarget(self, action: #selector(backgroundToggled(_:)), for: .valueChanged)
            cell.accessoryView = toggle
            cell.selectionStyle = .none
        case .cancelUpdate:
            config.text = "Stop library update"; config.image = UIImage(systemName: "stop.circle")
            config.secondaryText = core.isLibraryUpdateRunning() ? "Running" : nil
        case .adultContent:
            config.text = "Show 18+ content"; config.image = UIImage(systemName: "eye")
            let toggle = UISwitch()
            toggle.isOn = core.adultEnabled()
            toggle.addTarget(self, action: #selector(adultToggled(_:)), for: .valueChanged)
            cell.accessoryView = toggle
            cell.selectionStyle = .none
        case .mangalibToken:
            config.text = "MangaLib token"
            config.secondaryText = (core.setting(key: Self.mangalibTokenKey) ?? "").isEmpty ? "Not set" : "Set"
            config.image = UIImage(systemName: "key")
            cell.accessoryType = .disclosureIndicator
        case .updateLibrary:
            config.text = "Update library now"; config.image = UIImage(systemName: "arrow.clockwise")
        case .cacheSize:
            config.text = "Image cache"
            config.secondaryText = ByteCountFormatter.string(fromByteCount: Int64(core.imageCacheSize()), countStyle: .file)
            config.image = UIImage(systemName: "externaldrive")
        case .clearCache:
            config.text = "Clear image cache"; config.image = UIImage(systemName: "trash")
        case .about:
            config.text = "Velvet"
            config.secondaryText = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
            config.image = UIImage(systemName: "info.circle")
            cell.accessoryType = .disclosureIndicator
        }
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        switch Row.allCases[indexPath.row] {
        case .categories:
            navigationController?.pushViewController(CategoriesViewController(), animated: true)
        case .tracking:
            navigationController?.pushViewController(TrackingSettingsViewController(), animated: true)
        case .history:
            navigationController?.pushViewController(HistoryViewController(), animated: true)
        case .backups:
            navigationController?.pushViewController(BackupViewController(), animated: true)
        case .cancelUpdate:
            core.cancelLibraryUpdate()
            tableView.reloadData()
        case .backgroundUpdates:
            break
        case .adultContent:
            break
        case .mangalibToken:
            editMangaLibToken()
        case .updateLibrary:
            Task { @MainActor [self] in
                do {
                    let s = try await core.updateLibrary()
                    let title = s.cancelled ? "Update stopped" : (s.offline ? "No connection" : "Library updated")
                    let alert = UIAlertController(
                        title: title,
                        message: "\(s.updatedManga) titles checked, \(s.newChapters) new chapters, \(s.failed) failed.",
                        preferredStyle: .alert)
                    alert.addAction(UIAlertAction(title: "OK", style: .default))
                    present(alert, animated: true)
                } catch { showError(error) }
            }
        case .clearCache:
            try? core.clearImageCache()
            imagePipeline.dropMemoryCache()
            tableView.reloadData()
        case .about:
            navigationController?.pushViewController(AboutViewController(), animated: true)
        case .cacheSize:
            break
        }
    }
}

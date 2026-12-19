import UIKit
import UniformTypeIdentifiers

/// Create, export, import and restore backups.
final class BackupViewController: UITableViewController, UIDocumentPickerDelegate {
    private enum Section: Int, CaseIterable { case create, saved }

    private var files: [BackupFile] = []
    private var includeDownloads = false
    private var busy = false

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Backups"
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Import", style: .plain, target: self, action: #selector(importTapped))
        reload()
    }

    private func reload() {
        files = core.backups()
        tableView.reloadData()
    }

    override func numberOfSections(in tableView: UITableView) -> Int { Section.allCases.count }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        section == Section.saved.rawValue ? "Saved backups" : nil
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        switch Section(rawValue: section)! {
        case .create:
            return "A backup holds the library, categories, history, reading progress, settings, filter choices and tracker links. Account tokens are never included. Offline chapters can be added (the file gets large)."
        case .saved:
            return files.isEmpty ? "No backups yet." : "Tap a backup to restore it; swipe to share or delete."
        }
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        Section(rawValue: section)! == .create ? 2 : files.count
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        var config = UIListContentConfiguration.subtitleCell()
        cell.accessoryView = nil
        cell.accessoryType = .none
        switch Section(rawValue: indexPath.section)! {
        case .create:
            if indexPath.row == 0 {
                config.text = "Include offline downloads"
                let toggle = UISwitch()
                toggle.isOn = includeDownloads
                toggle.addTarget(self, action: #selector(includeToggled(_:)), for: .valueChanged)
                cell.accessoryView = toggle
                cell.selectionStyle = .none
            } else {
                config.text = busy ? "Working…" : "Create backup"
                config.image = UIImage(systemName: "externaldrive.badge.plus")
                config.textProperties.color = Theme.accent
                cell.selectionStyle = .default
            }
        case .saved:
            let f = files[indexPath.row]
            config.text = f.name
            config.secondaryText = Formatters.relativeDate(millis: f.modifiedAt) + " · "
                + ByteCountFormatter.string(fromByteCount: Int64(f.sizeBytes), countStyle: .file)
            cell.selectionStyle = .default
        }
        cell.contentConfiguration = config
        return cell
    }

    @objc private func includeToggled(_ sender: UISwitch) { includeDownloads = sender.isOn }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        switch Section(rawValue: indexPath.section)! {
        case .create:
            if indexPath.row == 1 { createBackup() }
        case .saved:
            prepareRestore(path: files[indexPath.row].path)
        }
    }

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        guard Section(rawValue: indexPath.section)! == .saved else { return nil }
        let file = files[indexPath.row]
        let delete = UIContextualAction(style: .destructive, title: "Delete") { [weak self] _, _, done in
            do { try core.deleteBackup(path: file.path) } catch { self?.showError(error) }
            self?.reload(); done(true)
        }
        let share = UIContextualAction(style: .normal, title: "Share") { [weak self] _, _, done in
            self?.share(path: file.path, from: tableView.cellForRow(at: indexPath))
            done(true)
        }
        share.backgroundColor = Theme.accent
        return UISwipeActionsConfiguration(actions: [delete, share])
    }

    // MARK: Create / export

    private func createBackup() {
        guard !busy else { return }
        busy = true
        tableView.reloadData()
        let withDownloads = includeDownloads
        Task { @MainActor [self] in
            defer { busy = false; reload() }
            do {
                let path = try await core.createBackup(includeDownloads: withDownloads)
                share(path: path, from: tableView.cellForRow(at: IndexPath(row: 1, section: 0)))
            } catch { showError(error, title: "Backup failed") }
        }
    }

    private func share(path: String, from source: UIView?) {
        let sheet = UIActivityViewController(activityItems: [URL(fileURLWithPath: path)], applicationActivities: nil)
        sheet.popoverPresentationController?.sourceView = source ?? view
        present(sheet, animated: true)
    }

    // MARK: Import / restore

    @objc private func importTapped() {
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.data], asCopy: true)
        picker.delegate = self
        present(picker, animated: true)
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let url = urls.first else { return }
        // `asCopy` hands us a private copy in tmp; the core verifies it before anything is changed.
        prepareRestore(path: url.path)
    }

    private func prepareRestore(path: String) {
        Task { @MainActor [self] in
            do {
                let info = try await core.inspectBackup(path: path)     // verifies format, version and checksums
                let date = Date(timeIntervalSince1970: TimeInterval(info.createdAt) / 1000)
                let message = "\(info.mangaCount) titles, \(info.chapterCount) chapters, \(info.categoryCount) categories, "
                    + "\(info.historyCount) history entries\(info.includesDownloads ? ", \(info.downloadCount) offline chapters" : "").\n"
                    + "Created \(DateFormatter.localizedString(from: date, dateStyle: .medium, timeStyle: .short)). "
                    + "Your current library is saved first, so a restore can be undone."
                let alert = UIAlertController(title: "Restore backup?", message: message, preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "Merge into library", style: .default) { [weak self] _ in
                    self?.restore(path: path, mode: .merge)
                })
                alert.addAction(UIAlertAction(title: "Replace library", style: .destructive) { [weak self] _ in
                    self?.restore(path: path, mode: .replace)
                })
                alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
                present(alert, animated: true)
            } catch { showError(error, title: "Not a usable backup") }
        }
    }

    private func restore(path: String, mode: RestoreMode) {
        Task { @MainActor [self] in
            do {
                let s = try await core.restoreBackup(path: path, mode: mode)
                var text = "\(s.manga) titles, \(s.chapters) chapters, \(s.history) history entries, \(s.downloads) offline chapters restored."
                if s.trackerEntriesSkipped > 0 {
                    text += "\n\(s.trackerEntriesSkipped) tracker links need their account: sign in under Tracking and link again."
                }
                let alert = UIAlertController(title: "Backup restored", message: text, preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "OK", style: .default))
                present(alert, animated: true)
                reload()
            } catch { showError(error, title: "Restore failed – nothing was changed") }
        }
    }
}

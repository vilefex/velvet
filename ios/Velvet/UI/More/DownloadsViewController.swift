import UIKit

/// Offline downloads: queue with progress, pause / resume / cancel / retry, and storage management.
final class DownloadsViewController: UITableViewController {
    private enum Section: Int, CaseIterable { case queue, storage }

    private var items: [DownloadItem] = []
    private var storage: DownloadStorage?
    private var timer: Timer?

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Downloads"
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        navigationItem.rightBarButtonItem = UIBarButtonItem(image: UIImage(systemName: "ellipsis.circle"), menu: makeMenu())
        reload()
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        // Progress is read from the core once a second while the screen is visible.
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.reload() }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        timer?.invalidate()
        timer = nil
    }

    private func makeMenu() -> UIMenu {
        UIMenu(children: [
            UIAction(title: "Pause all", image: UIImage(systemName: "pause")) { [weak self] _ in
                do { try core.downloadsPauseAll() } catch { self?.showError(error) }
                self?.reload()
            },
            UIAction(title: "Resume all", image: UIImage(systemName: "play")) { [weak self] _ in
                do { try core.downloadsResumeAll() } catch { self?.showError(error) }
                self?.reload()
            },
            UIAction(title: "Retry failed", image: UIImage(systemName: "arrow.clockwise")) { [weak self] _ in
                do { _ = try core.downloadsRetryFailed() } catch { self?.showError(error) }
                self?.reload()
            },
            UIAction(title: "Delete read chapters", image: UIImage(systemName: "eye.slash")) { [weak self] _ in
                do { _ = try core.downloadsDeleteRead() } catch { self?.showError(error) }
                self?.reload()
            },
            UIAction(title: "Delete all downloads", image: UIImage(systemName: "trash"), attributes: .destructive) { [weak self] _ in
                self?.confirm("Delete every downloaded chapter?") {
                    do { try core.downloadsDeleteAll() } catch { self?.showError(error) }
                    self?.reload()
                }
            },
        ])
    }

    private func confirm(_ message: String, _ action: @escaping () -> Void) {
        let alert = UIAlertController(title: message, message: nil, preferredStyle: .actionSheet)
        alert.addAction(UIAlertAction(title: "Delete", style: .destructive) { _ in action() })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.popoverPresentationController?.barButtonItem = navigationItem.rightBarButtonItem
        present(alert, animated: true)
    }

    private func reload() {
        let newItems = (try? core.downloads()) ?? []
        let newStorage = try? core.downloadStorage()
        let changed = newItems.map { "\($0.chapterId)\($0.state)\($0.pagesDone)" } != items.map { "\($0.chapterId)\($0.state)\($0.pagesDone)" }
            || newStorage?.totalBytes != storage?.totalBytes
        items = newItems
        storage = newStorage
        if changed { tableView.reloadData() }
    }

    // MARK: Data source

    override func numberOfSections(in tableView: UITableView) -> Int { Section.allCases.count }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        switch Section(rawValue: section)! {
        case .queue: return items.isEmpty ? nil : "Queue"
        case .storage: return "Storage"
        }
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        switch Section(rawValue: section)! {
        case .queue: return items.isEmpty ? "Nothing is downloading. Use the download menu on a title to save chapters for offline reading." : nil
        case .storage: return "Downloaded chapters are kept separately from the image cache, survive restarts and open without a connection."
        }
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        switch Section(rawValue: section)! {
        case .queue: return items.count
        case .storage: return 1 + (storage?.manga.count ?? 0)
        }
    }

    private func describe(_ item: DownloadItem) -> String {
        switch item.state {
        case .queued: return "Queued"
        case .downloading: return "Downloading \(item.pagesDone)/\(item.pagesTotal)"
        case .paused: return "Paused · \(item.pagesDone)/\(item.pagesTotal)"
        case .failed: return "Failed: \(item.error ?? "unknown error")"
        case .completed: return "Downloaded · \(ByteCountFormatter.string(fromByteCount: Int64(item.bytes), countStyle: .file))"
        }
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        var config = UIListContentConfiguration.subtitleCell()
        cell.accessoryView = nil
        cell.selectionStyle = .none
        switch Section(rawValue: indexPath.section)! {
        case .queue:
            let item = items[indexPath.row]
            config.text = "\(item.mangaTitle) – \(item.chapterName)"
            config.secondaryText = describe(item)
            config.secondaryTextProperties.color = item.state == .failed ? .systemRed : .secondaryLabel
            if item.state == .downloading || item.state == .queued || item.state == .paused {
                let bar = UIProgressView(progressViewStyle: .default)
                bar.frame.size.width = 56
                bar.progress = item.pagesTotal > 0 ? Float(item.pagesDone) / Float(item.pagesTotal) : 0
                cell.accessoryView = bar
            }
        case .storage:
            if indexPath.row == 0 {
                config.text = "Total"
                config.secondaryText = "\(storage?.chapters ?? 0) chapters · "
                    + ByteCountFormatter.string(fromByteCount: Int64(storage?.totalBytes ?? 0), countStyle: .file)
            } else if let m = storage?.manga[indexPath.row - 1] {
                config.text = m.mangaTitle
                config.secondaryText = "\(m.chapters) chapters · " + ByteCountFormatter.string(fromByteCount: Int64(m.bytes), countStyle: .file)
            }
        }
        cell.contentConfiguration = config
        return cell
    }

    // MARK: Actions

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        switch Section(rawValue: indexPath.section)! {
        case .queue:
            let item = items[indexPath.row]
            let remove = UIContextualAction(style: .destructive, title: item.state == .completed ? "Delete" : "Cancel") { [weak self] _, _, done in
                do { try core.downloadCancel(chapterId: item.chapterId) } catch { self?.showError(error) }
                self?.reload(); done(true)
            }
            var actions = [remove]
            switch item.state {
            case .downloading, .queued:
                actions.append(toggle("Pause", "pause", .systemOrange) { try core.downloadPause(chapterId: item.chapterId) })
            case .paused, .failed:
                actions.append(toggle(item.state == .failed ? "Retry" : "Resume", "play", Theme.accent) {
                    try core.downloadResume(chapterId: item.chapterId)
                })
            case .completed: break
            }
            return UISwipeActionsConfiguration(actions: actions)
        case .storage:
            guard indexPath.row > 0, let m = storage?.manga[indexPath.row - 1] else { return nil }
            let delete = UIContextualAction(style: .destructive, title: "Delete") { [weak self] _, _, done in
                do { try core.downloadsDeleteManga(mangaId: m.mangaId) } catch { self?.showError(error) }
                self?.reload(); done(true)
            }
            return UISwipeActionsConfiguration(actions: [delete])
        }
    }

    private func toggle(_ title: String, _ symbol: String, _ color: UIColor, _ run: @escaping () throws -> Void) -> UIContextualAction {
        let action = UIContextualAction(style: .normal, title: title) { [weak self] _, _, done in
            do { try run() } catch { self?.showError(error) }
            self?.reload(); done(true)
        }
        action.image = UIImage(systemName: symbol)
        action.backgroundColor = color
        return action
    }
}

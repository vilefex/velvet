import UIKit

/// Downloads → Queue: chapters that are waiting, running, paused or failed, with progress and controls.
final class DownloadQueueViewController: UITableViewController {
    private var items: [DownloadItem] = []
    private var timer: Timer?

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Download queue"
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        navigationItem.rightBarButtonItem = UIBarButtonItem(image: UIImage(systemName: "ellipsis.circle"), menu: makeMenu())
        reload()
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.reload() }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        timer?.invalidate()
        timer = nil
    }

    private func makeMenu() -> UIMenu {
        func run(_ work: @escaping () throws -> Void) -> UIActionHandler {
            { [weak self] _ in
                do { try work() } catch { self?.showError(error) }
                self?.reload()
            }
        }
        return UIMenu(children: [
            UIAction(title: "Pause all", image: UIImage(systemName: "pause"), handler: run { try core.downloadsPauseAll() }),
            UIAction(title: "Resume all", image: UIImage(systemName: "play"), handler: run { try core.downloadsResumeAll() }),
            UIAction(title: "Retry failed", image: UIImage(systemName: "arrow.clockwise"), handler: run { _ = try core.downloadsRetryFailed() }),
        ])
    }

    private func reload() {
        let queue = ((try? core.downloads()) ?? []).filter { $0.state != .completed }
        let signature = { (list: [DownloadItem]) in list.map { "\($0.chapterId)\($0.state)\($0.pagesDone)\($0.error ?? "")" } }
        guard signature(queue) != signature(items) else { return }
        items = queue
        tableView.reloadData()
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        items.isEmpty ? "Nothing is downloading. Tap the download button next to a chapter on a title page." : nil
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { items.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        let item = items[indexPath.row]
        var config = UIListContentConfiguration.subtitleCell()
        config.text = "\(item.mangaTitle) – \(item.chapterName)"
        config.textProperties.numberOfLines = 2
        config.secondaryText = DownloadPresentation.status(item)
        config.secondaryTextProperties.numberOfLines = 3
        config.secondaryTextProperties.color = item.state == .failed ? .systemRed : .secondaryLabel
        cell.contentConfiguration = config
        let button = ChapterDownloadButton()
        button.configure(item: item) { [weak self] action in
            do { try action.perform(chapterID: item.chapterId) } catch { self?.showError(error) }
            self?.reload()
        }
        cell.accessoryView = button
        cell.selectionStyle = .none
        return cell
    }

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        let item = items[indexPath.row]
        let remove = UIContextualAction(style: .destructive, title: "Cancel") { [weak self] _, _, done in
            do { try core.downloadCancel(chapterId: item.chapterId) } catch { self?.showError(error) }
            self?.reload(); done(true)
        }
        var actions = [remove]
        switch item.state {
        case .downloading, .queued:
            actions.append(toggle("Pause", "pause", .systemOrange) { try core.downloadPause(chapterId: item.chapterId) })
        case .paused, .failed:
            actions.append(toggle(item.state == .failed ? "Retry" : "Resume", "play", Theme.accent) { try core.downloadResume(chapterId: item.chapterId) })
        case .completed: break
        }
        return UISwipeActionsConfiguration(actions: actions)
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

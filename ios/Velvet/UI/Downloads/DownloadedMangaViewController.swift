import UIKit

/// The downloaded chapters of one title (Downloads → card). Tapping a downloaded chapter opens the regular
/// reader on the local pages; chapters still downloading show their progress and can be paused or cancelled.
final class DownloadedMangaViewController: UIViewController, UITableViewDataSource, UITableViewDelegate {
    private let mangaID: Int64
    private var entry: DownloadedManga?
    private var items: [DownloadItem] = []
    private var timer: Timer?
    private let tableView = UITableView(frame: .zero, style: .plain)
    private let header = DownloadedMangaHeaderView()
    private let separator = UIView()
    private let emptyLabel = UILabel()

    init(mangaID: Int64) {
        self.mangaID = mangaID
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        navigationItem.largeTitleDisplayMode = .never
        // Title info lives in its own area above the list; the list scrolls underneath it, never behind it.
        header.translatesAutoresizingMaskIntoConstraints = false
        separator.translatesAutoresizingMaskIntoConstraints = false
        separator.backgroundColor = .separator
        tableView.translatesAutoresizingMaskIntoConstraints = false
        tableView.dataSource = self
        tableView.delegate = self
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "chapter")
        tableView.contentInsetAdjustmentBehavior = .automatic
        tableView.sectionHeaderTopPadding = 0
        view.addSubview(tableView)
        view.addSubview(header)
        view.addSubview(separator)
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: guide.topAnchor),
            header.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            header.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            separator.topAnchor.constraint(equalTo: header.bottomAnchor),
            separator.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            separator.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            separator.heightAnchor.constraint(equalToConstant: 1 / UIScreen.main.scale),
            tableView.topAnchor.constraint(equalTo: separator.bottomAnchor),
            tableView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            tableView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            tableView.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            // On a landscape phone the list keeps at least half of the screen.
            header.heightAnchor.constraint(lessThanOrEqualTo: guide.heightAnchor, multiplier: 0.5),
        ])
        reload(force: true)
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload(force: true)
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.reload(force: false) }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        timer?.invalidate()
        timer = nil
    }

    private func signature(_ list: [DownloadItem]) -> [String] {
        list.map { "\($0.chapterId)|\($0.state)|\($0.pagesDone)|\($0.read)|\($0.error ?? "")" }
    }

    private func reload(force: Bool) {
        let list = (try? core.mangaDownloads(mangaId: mangaID)) ?? []
        let library = (try? core.downloadsLibrary()) ?? []
        entry = library.first { $0.mangaId == mangaID }
        if list.isEmpty || entry == nil {
            // everything of this title was removed: the card is gone, so is this screen
            if isViewLoaded, view.window != nil { navigationController?.popViewController(animated: true) }
            return
        }
        if let entry {
            title = entry.title
            let bases = core.sources().first { $0.id == entry.sourceId }?.baseUrl
            header.configure(entry: entry, referer: bases)
        }
        guard force || signature(list) != signature(items) else { return }
        items = list
        tableView.reloadData()
        navigationItem.rightBarButtonItem = UIBarButtonItem(image: UIImage(systemName: "ellipsis.circle"), menu: makeMenu())
    }

    private func makeMenu() -> UIMenu {
        let hasActive = items.contains { DownloadPresentation.isActive($0.state) || $0.state == .failed }
        var actions: [UIMenuElement] = [
            UIAction(title: "Open title page", image: UIImage(systemName: "book")) { [weak self] _ in
                guard let self else { return }
                self.navigationController?.pushViewController(MangaDetailViewController(mangaID: self.mangaID), animated: true)
            },
        ]
        if hasActive {
            actions.append(UIAction(title: "Resume all", image: UIImage(systemName: "play")) { [weak self] _ in
                guard let self else { return }
                for i in self.items where i.state == .paused || i.state == .failed { try? core.downloadResume(chapterId: i.chapterId) }
                self.reload(force: true)
            })
            actions.append(UIAction(title: "Pause all", image: UIImage(systemName: "pause")) { [weak self] _ in
                guard let self else { return }
                for i in self.items where i.state == .queued || i.state == .downloading { try? core.downloadPause(chapterId: i.chapterId) }
                self.reload(force: true)
            })
        }
        actions.append(UIAction(title: "Delete all downloads", image: UIImage(systemName: "trash"), attributes: .destructive) { [weak self] _ in
            self?.confirmDeleteAll()
        })
        return UIMenu(children: actions)
    }

    private func confirmDeleteAll() {
        let alert = UIAlertController(title: "Delete all downloads of “\(title ?? "this title")”?",
                                      message: "The offline copies are removed from this device. The title stays in your library.",
                                      preferredStyle: .actionSheet)
        alert.addAction(UIAlertAction(title: "Delete", style: .destructive) { [weak self] _ in
            guard let self else { return }
            do { try core.downloadsDeleteManga(mangaId: self.mangaID) } catch { self.showError(error) }
            self.reload(force: true)
        })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.popoverPresentationController?.barButtonItem = navigationItem.rightBarButtonItem
        present(alert, animated: true)
    }

    // MARK: Table

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { items.count }

    func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        items.count == 1 ? "1 chapter" : "\(items.count) chapters"
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "chapter", for: indexPath)
        let item = items[indexPath.row]
        var config = UIListContentConfiguration.subtitleCell()
        config.text = item.chapterName
        config.textProperties.color = item.read ? .tertiaryLabel : .label
        var detail = [DownloadPresentation.status(item)]
        if item.state == .completed {
            if let s = item.scanlator, !s.isEmpty { detail.append(s) }
            if item.dateUpload > 0 { detail.append(Formatters.relativeDate(millis: item.dateUpload)) }
        }
        config.secondaryText = detail.joined(separator: " · ")
        config.secondaryTextProperties.numberOfLines = 3
        config.secondaryTextProperties.color = item.state == .failed ? .systemRed : (item.read ? .tertiaryLabel : .secondaryLabel)
        cell.contentConfiguration = config
        let button = ChapterDownloadButton()
        button.configure(item: item) { [weak self] action in
            do { try action.perform(chapterID: item.chapterId) } catch { self?.showError(error) }
            self?.reload(force: true)
        }
        cell.accessoryView = button
        return cell
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let item = items[indexPath.row]
        switch item.state {
        case .completed:
            presentDownloadedReader(mangaID: mangaID, chapterID: item.chapterId)
        case .failed:
            showError(VelvetError.Network(message: item.error ?? "The download failed."), title: "Download failed")
        default:
            break   // still downloading: the row shows its progress
        }
    }

    func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        let item = items[indexPath.row]
        let delete = UIContextualAction(style: .destructive, title: item.state == .completed ? "Delete" : "Cancel") { [weak self] _, _, done in
            do { try core.downloadDelete(chapterId: item.chapterId) } catch { self?.showError(error) }
            self?.reload(force: true)
            done(true)
        }
        return UISwipeActionsConfiguration(actions: [delete])
    }

    func tableView(_ tableView: UITableView, leadingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        let item = items[indexPath.row]
        guard item.state == .completed else { return nil }
        let action = UIContextualAction(style: .normal, title: item.read ? "Unread" : "Read") { [weak self] _, _, done in
            try? core.markChaptersRead(chapterIds: [item.chapterId], read: !item.read)
            self?.reload(force: true)
            done(true)
        }
        action.image = UIImage(systemName: item.read ? "eye.slash" : "eye")
        action.backgroundColor = Theme.accent
        return UISwipeActionsConfiguration(actions: [action])
    }
}

/// Cover, title, source and totals at the top of a downloaded title. Laid out with Auto Layout, so the height
/// follows the text (long titles wrap and are cut at three lines) and never overlaps the chapter list.
final class DownloadedMangaHeaderView: UIView {
    private let cover = UIImageView()
    private let titleLabel = UILabel()
    private let sourceLabel = UILabel()
    private let summaryLabel = UILabel()
    private var coverURL: String?
    private var loadTask: Task<Void, Never>?
    private let coverWidth: CGFloat = 76

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .systemBackground
        cover.contentMode = .scaleAspectFill
        cover.clipsToBounds = true
        cover.layer.cornerRadius = 8
        cover.layer.cornerCurve = .continuous
        cover.backgroundColor = .secondarySystemFill
        cover.translatesAutoresizingMaskIntoConstraints = false
        cover.setContentHuggingPriority(.required, for: .horizontal)
        titleLabel.font = .systemFont(ofSize: 20, weight: .bold)
        titleLabel.numberOfLines = 3
        titleLabel.lineBreakMode = .byTruncatingTail
        sourceLabel.font = .systemFont(ofSize: 14)
        sourceLabel.textColor = .secondaryLabel
        sourceLabel.numberOfLines = 2
        summaryLabel.font = .systemFont(ofSize: 14, weight: .semibold)
        summaryLabel.textColor = Theme.accent
        summaryLabel.numberOfLines = 2

        let texts = UIStackView(arrangedSubviews: [titleLabel, sourceLabel, summaryLabel])
        texts.axis = .vertical
        texts.alignment = .fill
        texts.spacing = 4
        texts.translatesAutoresizingMaskIntoConstraints = false
        addSubview(cover)
        addSubview(texts)

        let coverHeight = (coverWidth * Theme.coverAspect).rounded()
        NSLayoutConstraint.activate([
            cover.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 16),
            cover.topAnchor.constraint(equalTo: topAnchor, constant: 14),
            cover.widthAnchor.constraint(equalToConstant: coverWidth),
            cover.heightAnchor.constraint(equalToConstant: coverHeight),

            texts.leadingAnchor.constraint(equalTo: cover.trailingAnchor, constant: 14),
            texts.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -16),
            texts.topAnchor.constraint(equalTo: topAnchor, constant: 14),
        ])
        // Bottom margins are soft so the height cap set by the controller (landscape) can never be unsatisfiable.
        for item in [cover.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -14),
                     texts.bottomAnchor.constraint(lessThanOrEqualTo: bottomAnchor, constant: -14)] {
            item.priority = .defaultHigh
            item.isActive = true
        }
        clipsToBounds = true
        // The header is as tall as the taller of cover and text.
        let minimum = heightAnchor.constraint(greaterThanOrEqualToConstant: coverHeight + 28)
        minimum.priority = .defaultHigh
        minimum.isActive = true
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    func configure(entry: DownloadedManga, referer: String?) {
        titleLabel.text = entry.title
        sourceLabel.text = entry.sourceName
        summaryLabel.text = [DownloadPresentation.subtitle(entry), DownloadPresentation.bytes(entry.bytes)]
            .filter { !$0.isEmpty }.joined(separator: " · ")
        guard let url = entry.coverUrl, url != coverURL else { return }
        coverURL = url
        loadTask?.cancel()
        let request = CoverCell.request(url: url, referer: referer, width: coverWidth)
        loadTask = Task { [weak self] in
            guard let image = try? await imagePipeline.image(request), !Task.isCancelled else { return }
            await MainActor.run { if self?.coverURL == url { self?.cover.image = image } }
        }
    }
}

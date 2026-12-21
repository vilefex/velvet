import UIKit

/// The title page. Opened from Downloads (`downloadsOnly`) it is the very same page - same header, same rows,
/// same gestures - but lists only the chapters that are downloaded (or still downloading) on this device and
/// reads them offline.
final class MangaDetailViewController: UIViewController, UITableViewDelegate {
    private let mangaID: Int64
    private let downloadsOnly: Bool
    private var manga: StoredManga?
    private var chapters: [StoredChapter] = []
    private var chaptersByID: [Int64: StoredChapter] = [:]
    private var downloadItems: [Int64: DownloadItem] = [:]
    private var downloadTimer: Timer?

    private let tableView = UITableView(frame: .zero, style: .plain)
    private var dataSource: ChapterDataSource!
    private let header = MangaHeaderView()
    private let readButton = UIButton(type: .system)
    private let refresh = UIRefreshControl()

    init(mangaID: Int64, downloadsOnly: Bool = false) {
        self.mangaID = mangaID
        self.downloadsOnly = downloadsOnly
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        navigationItem.largeTitleDisplayMode = .never

        tableView.frame = view.bounds
        tableView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        tableView.delegate = self
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "chapter")
        if !downloadsOnly { tableView.refreshControl = refresh }
        tableView.allowsMultipleSelectionDuringEditing = true
        tableView.contentInset.bottom = 70
        tableView.verticalScrollIndicatorInsets.bottom = 70
        refresh.addTarget(self, action: #selector(refreshFromSource), for: .valueChanged)
        view.addSubview(tableView)

        dataSource = ChapterDataSource(tableView: tableView) { [weak self] tv, indexPath, id in
            let cell = tv.dequeueReusableCell(withIdentifier: "chapter", for: indexPath)
            guard let ch = self?.chaptersByID[id] else { return cell }
            var config = UIListContentConfiguration.subtitleCell()
            config.text = ch.name
            var details: [String] = []
            if ch.dateUpload > 0 { details.append(Formatters.relativeDate(millis: ch.dateUpload)) }
            if !ch.read && ch.lastPageRead > 0 { details.append("Page \(ch.lastPageRead + 1)") }
            if let s = ch.scanlator { details.append(s) }
            config.secondaryText = details.joined(separator: " · ")
            config.textProperties.color = ch.read ? .tertiaryLabel : .label
            config.secondaryTextProperties.color = ch.read ? .tertiaryLabel : .secondaryLabel
            cell.contentConfiguration = config
            cell.accessoryView = self?.accessory(for: ch)
            return cell
        }

        header.onFavorite = { [weak self] in self?.toggleFavorite() }
        header.onCategories = { [weak self] in self?.chooseCategories() }
        tableView.tableHeaderView = header

        readButton.setTitle("Start reading", for: .normal)
        readButton.titleLabel?.font = .systemFont(ofSize: 17, weight: .semibold)
        readButton.backgroundColor = Theme.accent
        readButton.setTitleColor(.white, for: .normal)
        readButton.layer.cornerRadius = 14
        readButton.layer.cornerCurve = .continuous
        readButton.addTarget(self, action: #selector(continueReading), for: .touchUpInside)
        view.addSubview(readButton)

        reload()
        if chapters.isEmpty, !downloadsOnly { refresh.beginRefreshing(); refreshFromSource() }
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
        downloadTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.refreshDownloadStates() }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        downloadTimer?.invalidate()
        downloadTimer = nil
        if tableView.isEditing { setSelecting(false) }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let safe = view.safeAreaInsets
        readButton.frame = CGRect(x: 16, y: view.bounds.height - safe.bottom - 58, width: view.bounds.width - 32, height: 50)
        let width = tableView.bounds.width
        if header.frame.width != width || header.needsResize {
            header.frame.size.width = width
            header.frame.size.height = header.fittingHeight(width: width)
            tableView.tableHeaderView = header
            header.needsResize = false
        }
    }

    private func reload() {
        guard let m = try? core.manga(id: mangaID) else { return }
        manga = m
        title = m.info.title
        chapters = (try? core.chapters(mangaId: mangaID)) ?? []
        loadDownloadStates()
        if downloadsOnly {
            // Downloads of another translator are kept too, so the list is not limited to the chosen one.
            var seen = Set(chapters.map { $0.id })
            let extra = ((try? core.downloadedChapters(mangaId: mangaID)) ?? []).filter { seen.insert($0.id).inserted }
            chapters = (chapters + extra).filter { downloadItems[$0.id] != nil }
            if chapters.isEmpty {
                // everything of this title was removed: it is gone from Downloads, so is this page
                if isViewLoaded, view.window != nil { navigationController?.popViewController(animated: true) }
                return
            }
        }
        chaptersByID = Dictionary(uniqueKeysWithValues: chapters.map { ($0.id, $0) })
        header.configure(manga: m, chapterCount: chapters.count)
        var snap = NSDiffableDataSourceSnapshot<Int, Int64>()
        snap.appendSections([0])
        snap.appendItems(chapters.map { $0.id })
        snap.reconfigureItems(chapters.map { $0.id })
        dataSource.apply(snap, animatingDifferences: false)
        updateReadButton()
        updateTranslatorMenu()
        view.setNeedsLayout()
    }

    /// Bar buttons: tracking, downloads and (when a title has several) the translator picker.
    private func updateTranslatorMenu() {
        if tableView.isEditing { return }
        var items: [UIBarButtonItem] = [
            UIBarButtonItem(image: UIImage(systemName: "arrow.triangle.2.circlepath"), style: .plain, target: self, action: #selector(openTracking)),
            downloadsOnly
                ? UIBarButtonItem(title: "Downloads", image: UIImage(systemName: "ellipsis.circle"), primaryAction: nil, menu: downloadsMenu())
                : UIBarButtonItem(title: "Download", image: UIImage(systemName: "arrow.down.circle"), primaryAction: nil, menu: downloadMenu()),
        ]
        let translators = downloadsOnly ? [] : ((try? core.translators(mangaId: mangaID)) ?? [])
        if translators.count > 1 {
            let current = manga?.translator
            let hasCurrent = current != nil && translators.contains { $0.name == current }
            var actions: [UIAction] = [
                UIAction(title: "Default", subtitle: "One entry per chapter", state: hasCurrent ? .off : .on) { [weak self] _ in
                    self?.chooseTranslator(nil)
                }
            ]
            for t in translators {
                actions.append(UIAction(title: t.name, subtitle: "\(t.chapterCount) chapters", state: (hasCurrent && t.name == current) ? .on : .off) { [weak self] _ in
                    self?.chooseTranslator(t.name)
                })
            }
            items.append(UIBarButtonItem(title: "Translator", image: UIImage(systemName: "person.2"), primaryAction: nil, menu: UIMenu(title: "Translator", children: actions)))
        }
        navigationItem.rightBarButtonItems = items
    }

    @objc private func openTracking() {
        navigationController?.pushViewController(MangaTrackingViewController(mangaID: mangaID), animated: true)
    }

    private func chooseTranslator(_ name: String?) {
        do {
            try core.setTranslator(mangaId: mangaID, translator: name)
            reload()
            tableView.setContentOffset(CGPoint(x: 0, y: -tableView.adjustedContentInset.top), animated: false)
        } catch {
            showError(error)
        }
    }

    /// Chapter to resume: the oldest unread one (the list is newest-first).
    private func resumeChapter() -> StoredChapter? {
        let list = readableChapters
        if let inProgress = list.filter({ !$0.read && $0.lastPageRead > 0 }).max(by: { $0.dateUpload > $1.dateUpload }) {
            return inProgress
        }
        return list.last(where: { !$0.read }) ?? list.first
    }

    /// Chapters that can be opened right now (offline: only the finished downloads).
    private var readableChapters: [StoredChapter] {
        downloadsOnly ? chapters.filter { downloadItems[$0.id]?.state == .completed } : chapters
    }

    private func openChapter(_ id: Int64) {
        guard downloadsOnly else { presentReader(mangaID: mangaID, chapterID: id); return }
        // Offline: the reader gets only the downloaded chapters; one that is still loading shows its progress.
        guard downloadItems[id]?.state == .completed else {
            if let item = downloadItems[id], item.state == .failed {
                showError(VelvetError.Network(message: item.error ?? "The download failed."), title: "Download failed")
            }
            return
        }
        presentDownloadedReader(mangaID: mangaID, chapterID: id)
    }

    private func updateReadButton() {
        readButton.isHidden = readableChapters.isEmpty || tableView.isEditing
        guard let ch = resumeChapter() else { return }
        let started = readableChapters.contains { $0.read || $0.lastPageRead > 0 }
        readButton.setTitle(started ? "Continue · \(ch.name)" : "Start reading", for: .normal)
    }

    @objc private func continueReading() {
        guard let ch = resumeChapter() else { return }
        openChapter(ch.id)
    }

    @objc private func refreshFromSource() {
        Task { @MainActor [self] in
            defer { refresh.endRefreshing() }
            do {
                _ = try await core.refreshManga(mangaId: mangaID)
                reload()
            } catch {
                showError(error, title: "Could not refresh")
            }
        }
    }

    private func toggleFavorite() {
        guard let m = manga else { return }
        let newValue = !m.favorite
        do {
            try core.setFavorite(mangaId: mangaID, favorite: newValue)
            reload()
            if newValue, !((try? core.categories()) ?? []).isEmpty { chooseCategories() }
        } catch {
            showError(error)
        }
    }

    private func chooseCategories() {
        let picker = CategoriesViewController(pickFor: mangaID)
        let nav = UINavigationController(rootViewController: picker)
        nav.modalPresentationStyle = .pageSheet
        present(nav, animated: true)
    }

    // MARK: Table delegate

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        if tableView.isEditing { updateSelectionBar(); return }
        tableView.deselectRow(at: indexPath, animated: true)
        guard let id = dataSource.itemIdentifier(for: indexPath) else { return }
        openChapter(id)
    }

    func tableView(_ tableView: UITableView, didDeselectRowAt indexPath: IndexPath) {
        if tableView.isEditing { updateSelectionBar() }
    }

    func tableView(_ tableView: UITableView, editingStyleForRowAt indexPath: IndexPath) -> UITableViewCell.EditingStyle { .none }

    func tableView(_ tableView: UITableView, leadingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        guard let id = dataSource.itemIdentifier(for: indexPath), let ch = chaptersByID[id] else { return nil }
        let action = UIContextualAction(style: .normal, title: ch.read ? "Unread" : "Read") { [weak self] _, _, done in
            try? core.markChaptersRead(chapterIds: [id], read: !ch.read)
            self?.reload()
            done(true)
        }
        action.image = UIImage(systemName: ch.read ? "eye.slash" : "eye")
        action.backgroundColor = Theme.accent
        return UISwipeActionsConfiguration(actions: [action])
    }

    func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        guard let id = dataSource.itemIdentifier(for: indexPath), let ch = chaptersByID[id] else { return nil }
        let bookmark = UIContextualAction(style: .normal, title: ch.bookmark ? "Remove" : "Bookmark") { [weak self] _, _, done in
            try? core.setChapterBookmark(chapterId: id, bookmark: !ch.bookmark)
            self?.reload()
            done(true)
        }
        bookmark.image = UIImage(systemName: "bookmark")
        bookmark.backgroundColor = .systemOrange
        let readAbove = UIContextualAction(style: .normal, title: "Read above") { [weak self] _, _, done in
            guard let self else { return }
            // The list is newest-first, so everything *below* is older; mark older ones as read.
            let older = self.chapters.suffix(from: indexPath.row).map { $0.id }
            try? core.markChaptersRead(chapterIds: older, read: true)
            self.reload()
            done(true)
        }
        readAbove.backgroundColor = .systemGray
        guard downloadsOnly else { return UISwipeActionsConfiguration(actions: [bookmark, readAbove]) }
        let finished = downloadItems[id]?.state == .completed
        let remove = UIContextualAction(style: .destructive, title: finished ? "Delete" : "Cancel") { [weak self] _, _, done in
            do { try core.downloadDelete(chapterId: id) } catch { self?.showError(error) }
            self?.refreshDownloadStates()
            done(true)
        }
        return UISwipeActionsConfiguration(actions: [remove, bookmark, readAbove])
    }
}

/// Cover, title, author, status, genres, description and action buttons.
final class MangaHeaderView: UIView {
    var onFavorite: (() -> Void)?
    var onCategories: (() -> Void)?
    var needsResize = false

    private let cover = UIImageView()
    private let titleLabel = UILabel()
    private let metaLabel = UILabel()
    private let genresLabel = UILabel()
    private let descriptionLabel = UILabel()
    private let favoriteButton = UIButton(type: .system)
    private let categoriesButton = UIButton(type: .system)
    private let countLabel = UILabel()
    private var coverURL: String?
    private var expanded = false

    override init(frame: CGRect) {
        super.init(frame: frame)
        cover.contentMode = .scaleAspectFill
        cover.clipsToBounds = true
        cover.layer.cornerRadius = 8
        cover.layer.cornerCurve = .continuous
        cover.backgroundColor = .secondarySystemFill

        titleLabel.font = .systemFont(ofSize: 22, weight: .bold)
        titleLabel.numberOfLines = 3
        metaLabel.font = .systemFont(ofSize: 14)
        metaLabel.textColor = .secondaryLabel
        metaLabel.numberOfLines = 3
        genresLabel.font = .systemFont(ofSize: 13)
        genresLabel.textColor = Theme.accent
        genresLabel.numberOfLines = 2
        descriptionLabel.font = .systemFont(ofSize: 15)
        descriptionLabel.numberOfLines = 4
        descriptionLabel.isUserInteractionEnabled = true
        descriptionLabel.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(toggleDescription)))
        countLabel.font = .systemFont(ofSize: 13, weight: .semibold)
        countLabel.textColor = .secondaryLabel

        favoriteButton.addTarget(self, action: #selector(favoriteTapped), for: .touchUpInside)
        categoriesButton.setImage(UIImage(systemName: "folder"), for: .normal)
        categoriesButton.setTitle(" Categories", for: .normal)
        categoriesButton.addTarget(self, action: #selector(categoriesTapped), for: .touchUpInside)

        [cover, titleLabel, metaLabel, genresLabel, descriptionLabel, favoriteButton, categoriesButton, countLabel].forEach(addSubview)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    @objc private func favoriteTapped() { onFavorite?() }
    @objc private func categoriesTapped() { onCategories?() }
    @objc private func toggleDescription() {
        expanded.toggle()
        descriptionLabel.numberOfLines = expanded ? 0 : 4
        needsResize = true
        superview?.setNeedsLayout()
        (superview as? UITableView)?.superview?.setNeedsLayout()
    }

    func configure(manga m: StoredManga, chapterCount: Int) {
        titleLabel.text = m.info.title
        var meta: [String] = []
        if let a = m.info.author, !a.isEmpty { meta.append(a) }
        if let a = m.info.artist, !a.isEmpty, a != m.info.author { meta.append(a) }
        switch m.info.status {
        case .ongoing: meta.append("Ongoing")
        case .completed: meta.append("Completed")
        case .hiatus: meta.append("On hiatus")
        case .cancelled: meta.append("Cancelled")
        case .unknown: break
        }
        metaLabel.text = meta.joined(separator: "\n")
        genresLabel.text = m.info.genres.joined(separator: " · ")
        descriptionLabel.text = m.info.description
        countLabel.text = "\(chapterCount) chapters"
        favoriteButton.setImage(UIImage(systemName: m.favorite ? "heart.fill" : "heart"), for: .normal)
        favoriteButton.setTitle(m.favorite ? " In library" : " Add to library", for: .normal)
        needsResize = true

        if let url = m.info.coverUrl, url != coverURL {
            coverURL = url
            let base = core.sources().first { $0.id == m.info.sourceId }?.baseUrl
            let request = CoverCell.request(url: url, referer: base, width: 110)
            if let hit = imagePipeline.cached(request) { cover.image = hit } else {
                Task { [weak self] in
                    guard let image = try? await imagePipeline.image(request) else { return }
                    await MainActor.run { self?.cover.image = image }
                }
            }
        }
    }

    private func layout(width: CGFloat, apply: Bool) -> CGFloat {
        let pad: CGFloat = 16
        let coverW: CGFloat = 110
        let coverH = coverW * Theme.coverAspect
        let textX = pad + coverW + 14
        let textW = width - textX - pad
        func h(_ l: UILabel, _ w: CGFloat) -> CGFloat {
            l.text?.isEmpty == false ? ceil(l.sizeThatFits(CGSize(width: w, height: .greatestFiniteMagnitude)).height) : 0
        }
        var y: CGFloat = 16
        let th = h(titleLabel, textW), mh = h(metaLabel, textW), gh = h(genresLabel, textW)
        if apply {
            cover.frame = CGRect(x: pad, y: y, width: coverW, height: coverH)
            titleLabel.frame = CGRect(x: textX, y: y, width: textW, height: th)
            metaLabel.frame = CGRect(x: textX, y: y + th + 6, width: textW, height: mh)
            genresLabel.frame = CGRect(x: textX, y: y + th + 6 + mh + 6, width: textW, height: gh)
        }
        y += max(coverH, th + mh + gh + 12) + 12
        if apply { favoriteButton.frame = CGRect(x: pad, y: y, width: 150, height: 36); categoriesButton.frame = CGRect(x: pad + 160, y: y, width: 140, height: 36) }
        y += 44
        let dh = h(descriptionLabel, width - pad * 2)
        if apply { descriptionLabel.frame = CGRect(x: pad, y: y, width: width - pad * 2, height: dh) }
        y += dh + (dh > 0 ? 12 : 0)
        if apply { countLabel.frame = CGRect(x: pad, y: y, width: width - pad * 2, height: 20) }
        return y + 28
    }

    func fittingHeight(width: CGFloat) -> CGFloat { layout(width: width, apply: false) }

    override func layoutSubviews() {
        super.layoutSubviews()
        _ = layout(width: bounds.width, apply: true)
    }
}

// MARK: - Offline downloads

/// Chapter rows can be put into selection mode (multi-select download / delete).
final class ChapterDataSource: UITableViewDiffableDataSource<Int, Int64> {
    override func tableView(_ tableView: UITableView, canEditRowAt indexPath: IndexPath) -> Bool { true }
}

extension MangaDetailViewController {
    fileprivate func loadDownloadStates() {
        let list = (try? core.mangaDownloads(mangaId: mangaID)) ?? []
        downloadItems = Dictionary(list.map { ($0.chapterId, $0) }, uniquingKeysWith: { $1 })
    }

    private func downloadSignature(_ items: [Int64: DownloadItem]) -> [Int64: String] {
        items.mapValues { "\($0.state)|\($0.pagesDone)|\($0.pagesTotal)" }
    }

    /// Keeps the chapter controls in step with the queue while downloads run.
    @objc fileprivate func refreshDownloadStates() {
        let before = downloadSignature(downloadItems)
        loadDownloadStates()
        guard before != downloadSignature(downloadItems) else { return }
        if downloadsOnly, Set(before.keys) != Set(downloadItems.keys) { reload(); return }
        if downloadsOnly { updateReadButton() }
        var snap = dataSource.snapshot()
        snap.reconfigureItems(snap.itemIdentifiers)
        dataSource.apply(snap, animatingDifferences: false)
    }

    /// The per-chapter download control (plus the bookmark mark, when set).
    fileprivate func accessory(for ch: StoredChapter) -> UIView? {
        if tableView.isEditing { return nil }
        let id = ch.id
        let button = ChapterDownloadButton()
        button.configure(item: downloadItems[id]) { [weak self] action in
            do { try action.perform(chapterID: id) } catch { self?.showError(error) }
            self?.refreshDownloadStates()
        }
        guard ch.bookmark else { return button }
        let mark = UIImageView(image: UIImage(systemName: "bookmark.fill"))
        mark.tintColor = .systemOrange
        mark.contentMode = .scaleAspectFit
        let stack = UIStackView(arrangedSubviews: [mark, button])
        stack.spacing = 2
        stack.alignment = .center
        stack.frame = CGRect(x: 0, y: 0, width: 20 + 2 + 36, height: 36)
        return stack
    }

    /// Menu of the page when it is opened from Downloads.
    fileprivate func downloadsMenu() -> UIMenu {
        let hasActive = downloadItems.values.contains { DownloadPresentation.isActive($0.state) || $0.state == .failed }
        var actions: [UIMenuElement] = [
            UIAction(title: "Select chapters…", image: UIImage(systemName: "checkmark.circle")) { [weak self] _ in self?.setSelecting(true) },
        ]
        if hasActive {
            actions.append(UIAction(title: "Resume all", image: UIImage(systemName: "play")) { [weak self] _ in
                guard let self else { return }
                for i in self.downloadItems.values where i.state == .paused || i.state == .failed { try? core.downloadResume(chapterId: i.chapterId) }
                self.refreshDownloadStates()
            })
            actions.append(UIAction(title: "Pause all", image: UIImage(systemName: "pause")) { [weak self] _ in
                guard let self else { return }
                for i in self.downloadItems.values where i.state == .queued || i.state == .downloading { try? core.downloadPause(chapterId: i.chapterId) }
                self.refreshDownloadStates()
            })
        }
        actions.append(UIAction(title: "Delete all downloads", image: UIImage(systemName: "trash"), attributes: .destructive) { [weak self] _ in
            self?.confirmDeleteAllDownloads()
        })
        return UIMenu(children: actions)
    }

    private func confirmDeleteAllDownloads() {
        let alert = UIAlertController(title: "Delete all downloads of “\(manga?.info.title ?? "this title")”?",
                                      message: "The offline copies are removed from this device. The title stays in your library.",
                                      preferredStyle: .actionSheet)
        alert.addAction(UIAlertAction(title: "Delete", style: .destructive) { [weak self] _ in
            guard let self else { return }
            do { try core.downloadsDeleteManga(mangaId: self.mangaID) } catch { self.showError(error) }
            self.refreshDownloadStates()
        })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.popoverPresentationController?.barButtonItem = navigationItem.rightBarButtonItems?.dropFirst().first
        present(alert, animated: true)
    }

    fileprivate func downloadMenu() -> UIMenu {
        // The list is newest-first, so the oldest unread chapters are at the end.
        let unread = { [weak self] () -> [StoredChapter] in
            (self?.chapters ?? []).filter { !$0.read }.reversed()
        }
        let enqueue = { [weak self] (ids: [Int64]) in
            guard let self, !ids.isEmpty else { return }
            do { _ = try core.downloadChapters(chapterIds: ids) } catch { self.showError(error) }
            self.refreshDownloadStates()
        }
        return UIMenu(title: "Download", children: [
            UIAction(title: "Select chapters…", image: UIImage(systemName: "checkmark.circle")) { [weak self] _ in self?.setSelecting(true) },
            UIAction(title: "Next 5 unread", image: UIImage(systemName: "5.circle")) { _ in enqueue(unread().prefix(5).map { $0.id }) },
            UIAction(title: "Next 10 unread", image: UIImage(systemName: "10.circle")) { _ in enqueue(unread().prefix(10).map { $0.id }) },
            UIAction(title: "All unread", image: UIImage(systemName: "arrow.down.circle")) { _ in enqueue(unread().map { $0.id }) },
            UIAction(title: "All chapters", image: UIImage(systemName: "arrow.down.circle.fill")) { [weak self] _ in enqueue((self?.chapters ?? []).reversed().map { $0.id }) },
            UIAction(title: "Delete downloads", image: UIImage(systemName: "trash"), attributes: .destructive) { [weak self] _ in
                guard let self else { return }
                do { try core.downloadsDeleteManga(mangaId: self.mangaID) } catch { self.showError(error) }
                self.refreshDownloadStates()
            },
        ])
    }

    // MARK: Selection mode

    fileprivate func setSelecting(_ on: Bool) {
        guard on != tableView.isEditing else { return }
        tableView.setEditing(on, animated: true)
        readButton.isHidden = on || readableChapters.isEmpty
        navigationController?.setToolbarHidden(!on, animated: true)
        if on {
            navigationItem.rightBarButtonItems = [UIBarButtonItem(title: "Done", style: .done, target: self, action: #selector(finishSelecting))]
            updateSelectionBar()
        } else {
            toolbarItems = nil
            title = manga?.info.title
            updateTranslatorMenu()
        }
        var snap = dataSource.snapshot()
        snap.reconfigureItems(snap.itemIdentifiers)
        dataSource.apply(snap, animatingDifferences: false)
    }

    @objc fileprivate func finishSelecting() { setSelecting(false) }

    fileprivate func selectedChapterIDs() -> [Int64] {
        // oldest first, so a batch downloads in reading order
        let selected = Set((tableView.indexPathsForSelectedRows ?? []).compactMap { dataSource.itemIdentifier(for: $0) })
        return chapters.reversed().map { $0.id }.filter { selected.contains($0) }
    }

    fileprivate func updateSelectionBar() {
        let ids = selectedChapterIDs()
        let all = UIBarButtonItem(title: ids.count == chapters.count ? "Deselect all" : "Select all", style: .plain,
                                  target: self, action: #selector(toggleSelectAll))
        let download = UIBarButtonItem(title: ids.isEmpty ? "Download" : "Download (\(ids.count))", style: .done,
                                       target: self, action: #selector(downloadSelected))
        download.isEnabled = !ids.isEmpty
        let remove = UIBarButtonItem(title: "Remove", style: .plain, target: self, action: #selector(removeSelected))
        remove.tintColor = .systemRed
        remove.isEnabled = ids.contains { downloadItems[$0] != nil }
        let flex = UIBarButtonItem.flexibleSpace()
        toolbarItems = [all, flex, download, flex, remove]
        title = ids.isEmpty ? manga?.info.title : "\(ids.count) selected"
    }

    @objc fileprivate func toggleSelectAll() {
        let everything = selectedChapterIDs().count == chapters.count
        for row in 0..<chapters.count {
            let path = IndexPath(row: row, section: 0)
            if everything { tableView.deselectRow(at: path, animated: false) }
            else { tableView.selectRow(at: path, animated: false, scrollPosition: .none) }
        }
        updateSelectionBar()
    }

    @objc fileprivate func downloadSelected() {
        let ids = selectedChapterIDs()
        guard !ids.isEmpty else { return }
        do { _ = try core.downloadChapters(chapterIds: ids) } catch { showError(error) }
        setSelecting(false)
        refreshDownloadStates()
    }

    @objc fileprivate func removeSelected() {
        let ids = selectedChapterIDs().filter { downloadItems[$0] != nil }
        guard !ids.isEmpty else { return }
        let alert = UIAlertController(title: "Remove \(ids.count) download\(ids.count == 1 ? "" : "s")?",
                                      message: "Offline copies and queued downloads of the selected chapters are removed.",
                                      preferredStyle: .actionSheet)
        alert.addAction(UIAlertAction(title: "Remove", style: .destructive) { [weak self] _ in
            for id in ids { try? core.downloadDelete(chapterId: id) }
            self?.setSelecting(false)
            self?.refreshDownloadStates()
        })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.popoverPresentationController?.barButtonItem = toolbarItems?.last
        present(alert, animated: true)
    }

    func tableView(_ tableView: UITableView, contextMenuConfigurationForRowAt indexPath: IndexPath, point: CGPoint) -> UIContextMenuConfiguration? {
        guard !tableView.isEditing, let id = dataSource.itemIdentifier(for: indexPath) else { return nil }
        let state = downloadItems[id]?.state
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { _ in
            var actions: [UIMenuElement] = []
            switch state {
            case .completed?:
                actions.append(UIAction(title: "Delete download", image: UIImage(systemName: "trash"), attributes: .destructive) { [weak self] _ in
                    try? core.downloadDelete(chapterId: id); self?.refreshDownloadStates()
                })
            case .downloading?, .queued?:
                actions.append(UIAction(title: "Cancel download", image: UIImage(systemName: "xmark.circle")) { [weak self] _ in
                    try? core.downloadCancel(chapterId: id); self?.refreshDownloadStates()
                })
            case .paused?, .failed?:
                actions.append(UIAction(title: "Resume download", image: UIImage(systemName: "play.circle")) { [weak self] _ in
                    try? core.downloadResume(chapterId: id); self?.refreshDownloadStates()
                })
            case nil:
                actions.append(UIAction(title: "Download", image: UIImage(systemName: "arrow.down.circle")) { [weak self] _ in
                    _ = try? core.downloadChapters(chapterIds: [id]); self?.refreshDownloadStates()
                })
            }
            return UIMenu(children: actions)
        }
    }
}

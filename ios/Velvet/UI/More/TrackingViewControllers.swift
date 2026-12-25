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

/// Manga detail → Tracking: link the title to entries on the signed-in services, edit chapters read, status
/// and score (for all linked trackers at once or one by one), sync.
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

    /// `all` edits every linked tracker together; it is only shown when there is something to edit.
    private enum Section { case all, linked, add }
    private enum BulkRow: CaseIterable { case chapters, status, score, sync }

    private var sections: [Section] { entries.isEmpty ? [.add] : [.all, .linked, .add] }

    override func numberOfSections(in tableView: UITableView) -> Int { sections.count }

    override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        switch sections[section] {
        case .all: return "All trackers"
        case .linked: return "Linked"
        case .add: return unlinked.isEmpty ? nil : "Add tracker"
        }
    }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        switch sections[section] {
        case .all: return "Changes here are sent to every linked tracker."
        case .linked: return nil
        case .add: return entries.isEmpty && unlinked.isEmpty ? "Sign in to a tracking service first (Accounts)." : nil
        }
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        switch sections[section] {
        case .all: return BulkRow.allCases.count
        case .linked: return entries.count
        case .add: return unlinked.count
        }
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        cell.accessoryType = .none
        switch sections[indexPath.section] {
        case .all:
            cell.contentConfiguration = bulkConfiguration(BulkRow.allCases[indexPath.row])
            if BulkRow.allCases[indexPath.row] != .sync { cell.accessoryType = .disclosureIndicator }
        case .linked:
            let e = entries[indexPath.row]
            var config = UIListContentConfiguration.subtitleCell()
            config.image = TrackerBrand.brand(for: e.service).logo(side: 36)
            config.text = e.title
            var parts = [serviceName(e.service), e.status.title, "ch. \(progressText(e))"]
            if e.score > 0 { parts.append("★ \(Formatters.chapterNumber(e.score))") }
            parts.append(e.dirty ? "waiting to sync" : (e.lastSynced > 0 ? "synced \(Formatters.relativeDate(millis: e.lastSynced * 1000))" : "not synced"))
            config.secondaryText = parts.joined(separator: " · ")
            config.secondaryTextProperties.color = e.dirty ? .systemOrange : .secondaryLabel
            cell.contentConfiguration = config
            cell.accessoryType = .disclosureIndicator
        case .add:
            let a = unlinked[indexPath.row]
            var config = UIListContentConfiguration.subtitleCell()
            config.image = TrackerBrand.brand(for: a.service).logo(side: 36)
            config.text = "\(serviceName(a.service)) · \(a.username)"
            config.secondaryText = "Search and link"
            cell.contentConfiguration = config
        }
        return cell
    }

    private func progressText(_ e: TrackEntry) -> String {
        Formatters.chapterNumber(e.progress) + (e.totalChapters > 0 ? "/\(e.totalChapters)" : "")
    }

    /// The value shared by all linked trackers, or "Mixed" when they differ.
    private func common(_ value: (TrackEntry) -> String) -> String {
        let values = Set(entries.map(value))
        return values.count == 1 ? values.first ?? "" : "Mixed"
    }

    private func bulkConfiguration(_ row: BulkRow) -> UIListContentConfiguration {
        var config = UIListContentConfiguration.valueCell()
        switch row {
        case .chapters:
            config.text = "Chapters read"
            config.image = UIImage(systemName: "book")
            config.secondaryText = common { Formatters.chapterNumber($0.progress) }
        case .status:
            config.text = "Status"
            config.image = UIImage(systemName: "bookmark")
            config.secondaryText = common { $0.status.title }
        case .score:
            config.text = "Score"
            config.image = UIImage(systemName: "star")
            config.secondaryText = common { $0.score > 0 ? Formatters.chapterNumber($0.score) : "none" }
        case .sync:
            config.text = "Sync all now"
            config.image = UIImage(systemName: "arrow.triangle.2.circlepath")
        }
        return config
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let cell = tableView.cellForRow(at: indexPath)
        switch sections[indexPath.section] {
        case .all:
            switch BulkRow.allCases[indexPath.row] {
            case .chapters: openChapterPicker()
            case .status: pickStatus(nil, from: cell)
            case .score: pickScore(nil, from: cell)
            case .sync: updateAll(TrackUpdate(status: nil, score: nil, progress: nil))
            }
        case .linked:
            entryActions(entries[indexPath.row], from: cell)
        case .add:
            let search = TrackerSearchViewController(mangaID: mangaID, account: unlinked[indexPath.row])
            search.onLinked = { [weak self] report in self?.reload(); self?.showReport(report) }
            navigationController?.pushViewController(search, animated: true)
        }
    }

    private func openChapterPicker() {
        let picker = TrackerChaptersViewController(mangaID: mangaID)
        // Sends the result to every tracker, including those without automatic updates.
        picker.onChanged = { [weak self] in self?.updateAll(TrackUpdate(status: nil, score: nil, progress: nil)) }
        navigationController?.pushViewController(picker, animated: true)
    }

    private func entryActions(_ e: TrackEntry, from source: UIView?) {
        let sheet = UIAlertController(title: e.title, message: serviceName(e.service), preferredStyle: .actionSheet)
        sheet.addAction(UIAlertAction(title: "Sync now", style: .default) { [weak self] _ in
            self?.run { try await core.trackSync(entryId: e.id) }
        })
        sheet.addAction(UIAlertAction(title: "Status: \(e.status.title)", style: .default) { [weak self] _ in self?.pickStatus(e, from: source) })
        sheet.addAction(UIAlertAction(title: "Score: \(e.score > 0 ? Formatters.chapterNumber(e.score) : "none")", style: .default) { [weak self] _ in self?.pickScore(e, from: source) })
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

    /// `entry == nil`: for all linked trackers.
    private func pickStatus(_ entry: TrackEntry?, from source: UIView?) {
        let sheet = UIAlertController(title: "Status", message: nil, preferredStyle: .actionSheet)
        for s in TrackStatus.all {
            sheet.addAction(UIAlertAction(title: s.title, style: .default) { [weak self] _ in
                self?.apply(TrackUpdate(status: s, score: nil, progress: nil), to: entry)
            })
        }
        sheet.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        sheet.popoverPresentationController?.sourceView = source ?? view
        present(sheet, animated: true)
    }

    private func pickScore(_ entry: TrackEntry?, from source: UIView?) {
        let sheet = UIAlertController(title: "Score", message: nil, preferredStyle: .actionSheet)
        for score in stride(from: 10, through: 0, by: -1) {
            sheet.addAction(UIAlertAction(title: score == 0 ? "No score" : "\(score)", style: .default) { [weak self] _ in
                self?.apply(TrackUpdate(status: nil, score: Double(score), progress: nil), to: entry)
            })
        }
        sheet.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        sheet.popoverPresentationController?.sourceView = source ?? view
        present(sheet, animated: true)
    }

    private func apply(_ update: TrackUpdate, to entry: TrackEntry?) {
        guard let entry else { updateAll(update); return }
        run { try await core.trackUpdate(entryId: entry.id, update: update) }
    }

    private func updateAll(_ update: TrackUpdate) {
        Task { @MainActor [self] in
            do {
                showBulkReport(try await core.trackUpdateAll(mangaId: mangaID, update: update))
            } catch { showError(error, title: "Sync failed") }
            reload()
        }
    }

    private func showBulkReport(_ result: BulkSyncReport) {
        var lines: [String] = []
        let pulled = result.reports.reduce(0) { $0 + Int($1.pulledChapters) }
        if pulled > 0 { lines.append("\(pulled) chapters marked as read from the trackers.") }
        for r in result.reports where !r.conflicts.isEmpty {
            lines.append("\(serviceName(r.entry.service)): \(r.conflicts.joined(separator: ", ")) changed on both sides.")
        }
        for failure in result.failed {
            let parts = failure.split(separator: ":", maxSplits: 1).map(String.init)
            lines.append(parts.count == 2 ? "\(serviceName(parts[0])):\(parts[1])" : failure)
        }
        guard !lines.isEmpty else { return }
        let alert = UIAlertController(title: result.failed.isEmpty ? "Tracking" : "Not everything was synced",
                                      message: lines.joined(separator: "\n"), preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        presentWhenPossible(alert)
    }

    /// The chapter picker reports back while it is still being popped.
    private func presentWhenPossible(_ alert: UIAlertController) {
        if let coordinator = navigationController?.transitionCoordinator {
            coordinator.animate(alongsideTransition: nil) { [weak self] _ in self?.present(alert, animated: true) }
        } else {
            present(alert, animated: true)
        }
    }

    private func pickProgress(_ e: TrackEntry) {
        let alert = UIAlertController(title: "Chapters read", message: "Chapters up to this number become read, later ones unread.", preferredStyle: .alert)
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
/// Results are shown as covers with titles, like every other list of titles.
final class TrackerSearchViewController: CoverGridViewController, UISearchBarDelegate {
    private let mangaID: Int64
    private let account: TrackerAccount
    private var results: [String: TrackSearchResult] = [:]
    private let search = UISearchController(searchResultsController: nil)
    private var searchTask: Task<Void, Never>?
    private var linking = false
    var onLinked: ((SyncReport) -> Void)?

    init(mangaID: Int64, account: TrackerAccount) {
        self.mangaID = mangaID
        self.account = account
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = serviceName(account.service)
        navigationItem.largeTitleDisplayMode = .never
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
        searchTask?.cancel()
        results = [:]
        apply(items: [])
        showMessage("Searching…")
        searchTask = Task { @MainActor [weak self, account] in
            do {
                let found = try await core.trackSearch(accountId: account.id, query: q)
                // A newer search replaced this one.
                if Task.isCancelled { return }
                self?.show(found)
            } catch {
                if Task.isCancelled { return }
                self?.showMessage("Search failed")
                self?.showError(error, title: "Search failed")
            }
        }
    }

    private func show(_ found: [TrackSearchResult]) {
        results = Dictionary(found.map { ($0.remoteId, $0) }, uniquingKeysWith: { first, _ in first })
        apply(items: found.map { r in
            let chapters = r.totalChapters > 0 ? "\(r.totalChapters) chapters" : nil
            let details = [chapters, r.publishingStatus].compactMap { $0 }.joined(separator: " · ")
            return CoverItem(id: r.remoteId, title: r.title, coverURL: r.coverUrl, referer: nil, badge: 0,
                             subtitle: details.isEmpty ? nil : details)
        })
        showMessage(found.isEmpty ? "Nothing found" : nil)
    }

    override func didSelect(item: CoverItem) {
        guard !linking, let found = results[item.id] else { return }
        linking = true
        Task { @MainActor [self] in
            defer { linking = false }
            do {
                let report = try await core.trackBind(mangaId: mangaID, accountId: account.id, found: found)
                navigationController?.popViewController(animated: true)
                onLinked?(report)
            } catch { showError(error, title: "Could not link") }
        }
    }
}

/// Chooses the chapters that are read. Tapping chapter 20 reads everything up to 20; tapping a read
/// chapter 15 clears 15 and everything after it.
final class TrackerChaptersViewController: UITableViewController {
    private let mangaID: Int64
    private var chapters: [StoredChapter] = []
    private var changed = false
    /// Called once on leaving, when anything was changed.
    var onChanged: (() -> Void)?

    init(mangaID: Int64) {
        self.mangaID = mangaID
        super.init(style: .plain)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Chapters read"
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        // For numbers the source has no chapter for.
        navigationItem.rightBarButtonItem = UIBarButtonItem(title: "Number…", style: .plain, target: self, action: #selector(enterNumber))
        reload()
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        guard isMovingFromParent, changed else { return }
        changed = false
        onChanged?()
    }

    private func reload() {
        chapters = (try? core.chapters(mangaId: mangaID)) ?? []
        tableView.reloadData()
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { chapters.count }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        chapters.isEmpty ? "No chapters loaded. Use “Number…” to set how many you have read." : nil
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        let ch = chapters[indexPath.row]
        var config = UIListContentConfiguration.cell()
        config.text = ch.name
        config.textProperties.color = ch.read ? .secondaryLabel : .label
        config.image = UIImage(systemName: ch.read ? "checkmark.circle.fill" : "circle")
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let ch = chapters[indexPath.row]
        do {
            try core.markChaptersRead(chapterIds: [ch.id], read: !ch.read)
            changed = true
        } catch { showError(error) }
        reload()
    }

    @objc private func enterNumber() {
        let alert = UIAlertController(title: "Chapters read", message: "Chapters up to this number become read, later ones unread.", preferredStyle: .alert)
        alert.addTextField { $0.keyboardType = .numberPad }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Save", style: .default) { [weak self] _ in
            guard let self, let n = Double(alert.textFields?.first?.text ?? "") else { return }
            Task { @MainActor [self] in
                do {
                    let result = try await core.trackUpdateAll(mangaId: self.mangaID, update: TrackUpdate(status: nil, score: nil, progress: n))
                    // The trackers have the number already.
                    self.changed = false
                    if !result.failed.isEmpty {
                        self.showError(VelvetError.Network(message: result.failed.joined(separator: "\n")), title: "Not everything was synced")
                    }
                } catch { self.showError(error, title: "Sync failed") }
                self.reload()
            }
        })
        present(alert, animated: true)
    }
}

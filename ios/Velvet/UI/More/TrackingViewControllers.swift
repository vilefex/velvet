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

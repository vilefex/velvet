import UIKit

/// Popular / latest / search listing of one source with infinite scrolling.
final class SourceViewController: CoverGridViewController, UISearchBarDelegate {
    private enum Mode: Int { case popular, latest }

    private var source: SourceInfo
    private var mode: Mode = .popular
    private var query = ""
    private var page: UInt32 = 1
    private var hasNext = true
    private var isLoading = false
    private var mangas: [MangaInfo] = []
    private var generation = 0   // invalidates responses of superseded requests
    private let search = UISearchController(searchResultsController: nil)
    /// Filters offered by the source (empty for sources without filters) and the saved choice.
    private var filters: [Filter] = []
    private var selections: [FilterSelection] = []
    private var filterButton: UIBarButtonItem?

    init(source: SourceInfo) {
        self.source = source
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = source.name
        navigationItem.largeTitleDisplayMode = .never

        search.searchBar.delegate = self
        search.obscuresBackgroundDuringPresentation = false
        search.searchBar.placeholder = "Search \(source.name)"
        navigationItem.searchController = search

        setUpModeControl()
        setUpBarButtons()
        selections = (try? core.savedFilters(sourceId: source.id)) ?? []
        loadFilters()
        reset()
    }

    /// Picks up what was changed in the source settings.
    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        guard let fresh = core.sources().first(where: { $0.id == source.id }) else { return }
        let changed = fresh.baseUrl != source.baseUrl
        source = fresh
        if changed { reset() }
    }

    private func setUpModeControl() {
        guard source.supportsLatest else { return }
        let seg = UISegmentedControl(items: ["Popular", "Latest"])
        seg.selectedSegmentIndex = 0
        seg.addTarget(self, action: #selector(modeChanged(_:)), for: .valueChanged)
        navigationItem.titleView = seg
    }

    /// The gear sits in the top right corner, the filter button (if any) next to it.
    private func setUpBarButtons() {
        let gear = UIBarButtonItem(image: UIImage(systemName: "gearshape"), style: .plain,
                                   target: self, action: #selector(openSettings))
        gear.accessibilityLabel = "Source settings"
        navigationItem.rightBarButtonItems = [gear] + [filterButton].compactMap { $0 }
    }

    @objc private func openSettings() {
        navigationController?.pushViewController(SourceSettingsViewController(source: source), animated: true)
    }

    private func loadFilters() {
        Task { @MainActor [self] in
            filters = (try? await core.browseFilters(sourceId: source.id)) ?? []
            guard !filters.isEmpty else { return }
            let button = UIBarButtonItem(image: nil, style: .plain, target: self, action: #selector(openFilters))
            filterButton = button
            setUpBarButtons()
            updateFilterButton()
        }
    }

    private func updateFilterButton() {
        let active = !selections.isEmpty
        filterButton?.image = UIImage(systemName: active ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
    }

    @objc private func openFilters() {
        let vc = FiltersViewController(sourceID: source.id, filters: filters, selections: selections)
        vc.onApply = { [weak self] applied in
            self?.selections = applied
            self?.updateFilterButton()
            self?.reset()
        }
        present(UINavigationController(rootViewController: vc), animated: true)
    }

    @objc private func modeChanged(_ sender: UISegmentedControl) {
        mode = Mode(rawValue: sender.selectedSegmentIndex) ?? .popular
        query = ""
        search.searchBar.text = nil
        reset()
    }

    func searchBarSearchButtonClicked(_ searchBar: UISearchBar) {
        query = searchBar.text?.trimmingCharacters(in: .whitespaces) ?? ""
        reset()
    }

    func searchBarCancelButtonClicked(_ searchBar: UISearchBar) {
        guard !query.isEmpty else { return }
        query = ""
        reset()
    }

    private func reset() {
        generation += 1
        page = 1
        hasNext = true
        isLoading = false
        mangas = []
        apply(items: [])
        loadNextPage()
    }

    private func loadNextPage() {
        guard hasNext, !isLoading else { return }
        isLoading = true
        let (gen, requestPage, q, m, id) = (generation, page, query, mode, source.id)
        showMessage(mangas.isEmpty ? "Loading…" : nil)
        Task { @MainActor [self] in
            do {
                let result: MangasPage
                if !q.isEmpty || !selections.isEmpty {
                    // Filter choices (saved per source) go to the extension together with the query.
                    result = try await core.searchFiltered(sourceId: id, query: q, page: requestPage, selections: selections)
                } else if m == .latest {
                    result = try await core.latest(sourceId: id, page: requestPage)
                } else {
                    result = try await core.popular(sourceId: id, page: requestPage)
                }
                guard gen == generation else { return }
                mangas += result.mangas
                hasNext = result.hasNext && !result.mangas.isEmpty
                page += 1
                isLoading = false
                render()
                showMessage(mangas.isEmpty ? "No results." : nil)
            } catch {
                guard gen == generation else { return }
                isLoading = false
                hasNext = false
                showMessage(mangas.isEmpty ? "Failed to load.\n\(error.localizedDescriptionForUser)\n\nPull down to retry." : nil)
                if mangas.isEmpty, error.verifyURL != nil { showError(error, title: "Verification needed") }
                collectionView.refreshControl = retryControl()
            }
        }
    }

    private func retryControl() -> UIRefreshControl {
        let rc = UIRefreshControl()
        rc.addTarget(self, action: #selector(retry(_:)), for: .valueChanged)
        return rc
    }

    @objc private func retry(_ sender: UIRefreshControl) {
        sender.endRefreshing()
        collectionView.refreshControl = nil
        reset()
    }

    private func render() {
        apply(items: mangas.map {
            CoverItem(id: $0.url, title: $0.title, coverURL: $0.coverUrl, referer: source.baseUrl, badge: 0)
        })
    }

    func collectionView(_ collectionView: UICollectionView, willDisplay cell: UICollectionViewCell, forItemAt indexPath: IndexPath) {
        if indexPath.item >= orderedIDs.count - 6 { loadNextPage() }
    }

    override func didSelect(item: CoverItem) {
        guard let manga = mangas.first(where: { $0.url == item.id }) else { return }
        do {
            let id = try core.saveManga(manga: manga)
            navigationController?.pushViewController(MangaDetailViewController(mangaID: id), animated: true)
        } catch {
            showError(error)
        }
    }
}

import UIKit

/// Popular / latest / search listing of one source with infinite scrolling.
final class SourceViewController: CoverGridViewController, UISearchBarDelegate {
    private enum Mode: Int { case popular, latest }

    private let source: SourceInfo
    private var mode: Mode = .popular
    private var query = ""
    private var page: UInt32 = 1
    private var hasNext = true
    private var isLoading = false
    private var mangas: [MangaInfo] = []
    private var generation = 0   // invalidates responses of superseded requests
    private let search = UISearchController(searchResultsController: nil)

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

        if source.supportsLatest {
            let seg = UISegmentedControl(items: ["Popular", "Latest"])
            seg.selectedSegmentIndex = 0
            seg.addTarget(self, action: #selector(modeChanged(_:)), for: .valueChanged)
            navigationItem.titleView = seg
        }
        reset()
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
                if !q.isEmpty {
                    result = try await core.search(sourceId: id, query: q, page: requestPage)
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

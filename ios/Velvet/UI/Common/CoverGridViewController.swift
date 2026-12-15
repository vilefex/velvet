import UIKit

/// Base class for the library and source listings: compositional layout,
/// diffable data source and image prefetching.
class CoverGridViewController: UIViewController, UICollectionViewDelegate, UICollectionViewDataSourcePrefetching {
    private(set) var collectionView: UICollectionView!
    private var dataSource: UICollectionViewDiffableDataSource<Int, String>!
    private(set) var itemsByID: [String: CoverItem] = [:]
    private(set) var orderedIDs: [String] = []
    private var prefetchWidth: CGFloat = 120

    private let messageLabel = UILabel()

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground

        collectionView = UICollectionView(frame: view.bounds, collectionViewLayout: makeLayout())
        collectionView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        collectionView.backgroundColor = .systemBackground
        collectionView.alwaysBounceVertical = true
        collectionView.delegate = self
        collectionView.prefetchDataSource = self
        collectionView.register(CoverCell.self, forCellWithReuseIdentifier: CoverCell.reuseID)
        collectionView.contentInsetAdjustmentBehavior = .automatic
        view.addSubview(collectionView)

        dataSource = UICollectionViewDiffableDataSource<Int, String>(collectionView: collectionView) { [weak self] cv, indexPath, id in
            let cell = cv.dequeueReusableCell(withReuseIdentifier: CoverCell.reuseID, for: indexPath) as! CoverCell
            if let item = self?.itemsByID[id] { cell.configure(with: item) }
            return cell
        }

        messageLabel.textAlignment = .center
        messageLabel.textColor = .secondaryLabel
        messageLabel.numberOfLines = 0
        messageLabel.font = .preferredFont(forTextStyle: .body)
        messageLabel.isHidden = true
        view.addSubview(messageLabel)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        messageLabel.frame = view.bounds.insetBy(dx: 32, dy: 0)
    }

    override func viewWillTransition(to size: CGSize, with coordinator: UIViewControllerTransitionCoordinator) {
        super.viewWillTransition(to: size, with: coordinator)
        coordinator.animate(alongsideTransition: { _ in self.collectionView.collectionViewLayout.invalidateLayout() })
    }

    // MARK: API for subclasses

    func showMessage(_ text: String?) {
        messageLabel.text = text
        messageLabel.isHidden = (text == nil)
    }

    /// Replaces the shown items. Existing items whose content changed are
    /// reconfigured in place instead of being deleted and re-inserted.
    func apply(items: [CoverItem], animated: Bool = false) {
        var snapshot = NSDiffableDataSourceSnapshot<Int, String>()
        snapshot.appendSections([0])
        var changed: [String] = []
        var newMap: [String: CoverItem] = [:]
        var ids: [String] = []
        for item in items where newMap[item.id] == nil {
            newMap[item.id] = item
            ids.append(item.id)
            if let old = itemsByID[item.id], old != item { changed.append(item.id) }
        }
        itemsByID = newMap
        orderedIDs = ids
        snapshot.appendItems(ids)
        snapshot.reconfigureItems(changed)
        dataSource.apply(snapshot, animatingDifferences: animated)
    }

    func didSelect(item: CoverItem) {}

    func collectionView(_ collectionView: UICollectionView, didSelectItemAt indexPath: IndexPath) {
        collectionView.deselectItem(at: indexPath, animated: true)
        if let id = dataSource.itemIdentifier(for: indexPath), let item = itemsByID[id] { didSelect(item: item) }
    }

    // MARK: Prefetching

    func collectionView(_ collectionView: UICollectionView, prefetchItemsAt indexPaths: [IndexPath]) {
        for ip in indexPaths {
            guard let id = dataSource.itemIdentifier(for: ip), let item = itemsByID[id], let url = item.coverURL else { continue }
            imagePipeline.preload(CoverCell.request(url: url, referer: item.referer, width: prefetchWidth))
        }
    }

    // MARK: Layout

    private func makeLayout() -> UICollectionViewLayout {
        UICollectionViewCompositionalLayout { [weak self] _, env in
            let width = env.container.effectiveContentSize.width
            let spacing: CGFloat = 10
            let inset: CGFloat = 12
            let columns = max(2, Int((width - inset * 2) / 120))
            let itemWidth = (width - inset * 2 - spacing * CGFloat(columns - 1)) / CGFloat(columns)
            let itemHeight = (itemWidth * Theme.coverAspect).rounded()
            self?.prefetchWidth = itemWidth

            let item = NSCollectionLayoutItem(layoutSize: .init(widthDimension: .fractionalWidth(1), heightDimension: .fractionalHeight(1)))
            let group = NSCollectionLayoutGroup.horizontal(
                layoutSize: .init(widthDimension: .fractionalWidth(1), heightDimension: .absolute(itemHeight)),
                repeatingSubitem: item, count: columns)
            group.interItemSpacing = .fixed(spacing)
            let section = NSCollectionLayoutSection(group: group)
            section.interGroupSpacing = spacing
            section.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: inset, bottom: 16, trailing: inset)
            return section
        }
    }
}

import UIKit

final class LibraryViewController: CoverGridViewController {
    private var category: LibraryCategory?
    private var items: [LibraryManga] = []
    private let refresh = UIRefreshControl()

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Library"
        navigationController?.navigationBar.prefersLargeTitles = true
        refresh.addTarget(self, action: #selector(updateLibrary), for: .valueChanged)
        collectionView.refreshControl = refresh
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
    }

    private func reload() {
        do {
            let list = try core.library(categoryId: category?.id)
            items = list
            apply(items: list.map { m in
                CoverItem(id: String(m.id), title: m.title, coverURL: m.coverUrl,
                          referer: sourceBase(m.sourceId), badge: Int(m.unreadCount))
            })
            showMessage(list.isEmpty ? "Your library is empty.\nBrowse a source and tap ♥ on a title to add it." : nil)
            buildMenu()
        } catch {
            showError(error)
        }
    }

    private func sourceBase(_ id: String) -> String? {
        core.sources().first { $0.id == id }?.baseUrl
    }

    private func buildMenu() {
        let categories = (try? core.categories()) ?? []
        var actions: [UIMenuElement] = [
            UIAction(title: "All", state: category == nil ? .on : .off) { [weak self] _ in
                self?.category = nil; self?.reload()
            }
        ]
        actions += categories.map { c in
            UIAction(title: c.name, state: category?.id == c.id ? .on : .off) { [weak self] _ in
                self?.category = c; self?.reload()
            }
        }
        navigationItem.rightBarButtonItem = UIBarButtonItem(
            image: UIImage(systemName: "line.3.horizontal.decrease.circle"),
            menu: UIMenu(title: "Category", children: actions))
    }

    @objc private func updateLibrary() {
        Task { @MainActor [self] in
            defer { refresh.endRefreshing() }
            do {
                let summary = try await core.updateLibrary()
                reload()
                if summary.newChapters > 0 || summary.failed > 0 {
                    navigationItem.prompt = "\(summary.newChapters) new chapters" + (summary.failed > 0 ? ", \(summary.failed) failed" : "")
                    DispatchQueue.main.asyncAfter(deadline: .now() + 3) { [weak self] in self?.navigationItem.prompt = nil }
                }
            } catch {
                showError(error)
            }
        }
    }

    override func didSelect(item: CoverItem) {
        guard let id = Int64(item.id) else { return }
        navigationController?.pushViewController(MangaDetailViewController(mangaID: id), animated: true)
    }
}

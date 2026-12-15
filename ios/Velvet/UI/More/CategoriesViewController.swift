import UIKit

/// Manage library categories, or (with `pickFor`) assign them to one manga.
final class CategoriesViewController: UITableViewController {
    private var categories: [LibraryCategory] = []
    private let pickFor: Int64?
    private var selected = Set<Int64>()

    init(pickFor: Int64? = nil) {
        self.pickFor = pickFor
        super.init(style: .insetGrouped)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = pickFor == nil ? "Categories" : "Set categories"
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        navigationItem.rightBarButtonItem = UIBarButtonItem(systemItem: .add, primaryAction: UIAction { [weak self] _ in self?.add() })
        if let id = pickFor {
            selected = Set((try? core.mangaCategories(mangaId: id)) ?? [])
            navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .done, primaryAction: UIAction { [weak self] _ in
                self?.dismiss(animated: true)
            })
        }
        reload()
    }

    private func reload() {
        categories = (try? core.categories()) ?? []
        tableView.reloadData()
    }

    private func add() {
        let alert = UIAlertController(title: "New category", message: nil, preferredStyle: .alert)
        alert.addTextField { $0.placeholder = "Name" }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Create", style: .default) { [weak self] _ in
            guard let name = alert.textFields?.first?.text, !name.isEmpty else { return }
            do { _ = try core.createCategory(name: name); self?.reload() } catch { self?.showError(error) }
        })
        present(alert, animated: true)
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { categories.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        let c = categories[indexPath.row]
        var config = UIListContentConfiguration.cell()
        config.text = c.name
        cell.contentConfiguration = config
        cell.accessoryType = selected.contains(c.id) ? .checkmark : .none
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        guard let manga = pickFor else { return }
        let id = categories[indexPath.row].id
        if selected.contains(id) { selected.remove(id) } else { selected.insert(id) }
        try? core.setMangaCategories(mangaId: manga, categoryIds: Array(selected))
        tableView.reloadRows(at: [indexPath], with: .none)
    }

    override func tableView(_ tableView: UITableView, trailingSwipeActionsConfigurationForRowAt indexPath: IndexPath) -> UISwipeActionsConfiguration? {
        guard pickFor == nil else { return nil }
        let delete = UIContextualAction(style: .destructive, title: "Delete") { [weak self] _, _, done in
            guard let self else { return }
            try? core.deleteCategory(id: self.categories[indexPath.row].id)
            self.reload()
            done(true)
        }
        return UISwipeActionsConfiguration(actions: [delete])
    }
}

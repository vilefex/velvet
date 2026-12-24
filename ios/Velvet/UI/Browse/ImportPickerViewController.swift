import UIKit

/// Lets the user check which titles found on a page go into the library.
final class ImportPickerViewController: UITableViewController {
    var onImport: ((ImportSummary) -> Void)?

    private let source: SourceInfo
    private let items: [ImportItem]
    private var selected: Set<Int>

    init(source: SourceInfo, items: [ImportItem]) {
        self.source = source
        self.items = items
        self.selected = Set(items.indices)
        super.init(style: .plain)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
        navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in
            self?.dismiss(animated: true)
        })
        updateButtons()
    }

    private func updateButtons() {
        title = "\(selected.count) of \(items.count)"
        let add = UIBarButtonItem(title: "Import", primaryAction: UIAction { [weak self] _ in self?.askList() })
        add.isEnabled = !selected.isEmpty
        let all = UIBarButtonItem(title: selected.count == items.count ? "None" : "All", primaryAction: UIAction { [weak self] _ in
            guard let self else { return }
            self.selected = self.selected.count == self.items.count ? [] : Set(self.items.indices)
            self.tableView.reloadData()
            self.updateButtons()
        })
        navigationItem.rightBarButtonItems = [add, all]
    }

    private func askList() {
        let alert = UIAlertController(title: "Category", message: "Leave empty to add without a category.", preferredStyle: .alert)
        alert.addTextField { [source] field in field.text = source.name }
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.addAction(UIAlertAction(title: "Import", style: .default) { [weak self] _ in
            self?.run(list: alert.textFields?.first?.text ?? "")
        })
        present(alert, animated: true)
    }

    private func run(list: String) {
        do {
            let chosen = selected.sorted().map { items[$0] }
            let summary = try core.importItems(sourceId: source.id, list: list, items: chosen)
            dismiss(animated: true) { [onImport] in onImport?(summary) }
        } catch {
            showError(error, title: "Import failed")
        }
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { items.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        let item = items[indexPath.row]
        var config = UIListContentConfiguration.subtitleCell()
        config.text = item.title.isEmpty ? item.url : item.title
        cell.contentConfiguration = config
        cell.accessoryType = selected.contains(indexPath.row) ? .checkmark : .none
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        if selected.remove(indexPath.row) == nil { selected.insert(indexPath.row) }
        tableView.reloadRows(at: [indexPath], with: .none)
        updateButtons()
    }
}

import UIKit

final class HistoryViewController: UITableViewController {
    private var items: [HistoryItem] = []

    init() { super.init(style: .plain) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "History"
        navigationController?.navigationBar.prefersLargeTitles = true
        tableView.register(ListCell.self, forCellReuseIdentifier: ListCell.reuseID)
        tableView.rowHeight = 84
        navigationItem.rightBarButtonItem = UIBarButtonItem(image: UIImage(systemName: "trash"), style: .plain, target: self, action: #selector(clear))
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
    }

    private func reload() {
        items = (try? core.history(limit: 300)) ?? []
        tableView.reloadData()
        tableView.backgroundView = items.isEmpty ? emptyLabel("Nothing read yet.") : nil
    }

    @objc private func clear() {
        let alert = UIAlertController(title: "Clear history?", message: nil, preferredStyle: .actionSheet)
        alert.addAction(UIAlertAction(title: "Clear", style: .destructive) { [weak self] _ in
            try? core.clearHistory()
            self?.reload()
        })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.popoverPresentationController?.barButtonItem = navigationItem.rightBarButtonItem
        present(alert, animated: true)
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { items.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: ListCell.reuseID, for: indexPath) as! ListCell
        let i = items[indexPath.row]
        cell.configure(title: i.mangaTitle, subtitle: i.chapterName,
                       trailing: Formatters.relativeDate(millis: i.readAt), coverURL: i.coverUrl)
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let i = items[indexPath.row]
        presentReader(mangaID: i.mangaId, chapterID: i.chapterId)
    }
}

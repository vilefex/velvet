import UIKit

final class UpdatesViewController: UITableViewController {
    private var items: [UpdateItem] = []

    init() { super.init(style: .plain) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Updates"
        navigationController?.navigationBar.prefersLargeTitles = true
        tableView.register(ListCell.self, forCellReuseIdentifier: ListCell.reuseID)
        tableView.rowHeight = 84
        refreshControl = UIRefreshControl()
        refreshControl?.addTarget(self, action: #selector(update), for: .valueChanged)
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
    }

    private func reload() {
        items = (try? core.recentUpdates(limit: 200)) ?? []
        tableView.reloadData()
        tableView.backgroundView = items.isEmpty ? emptyLabel("No recent updates.\nPull down to check your library.") : nil
    }

    @objc private func update() {
        Task { @MainActor [self] in
            defer { refreshControl?.endRefreshing() }
            _ = try? await core.updateLibrary()
            reload()
        }
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { items.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: ListCell.reuseID, for: indexPath) as! ListCell
        let i = items[indexPath.row]
        cell.configure(title: i.mangaTitle, subtitle: i.chapterName,
                       trailing: Formatters.relativeDate(millis: i.dateFetch), coverURL: i.coverUrl, dimmed: i.read)
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        let i = items[indexPath.row]
        presentReader(mangaID: i.mangaId, chapterID: i.chapterId)
    }
}

func emptyLabel(_ text: String) -> UILabel {
    let l = UILabel()
    l.text = text
    l.textAlignment = .center
    l.numberOfLines = 0
    l.textColor = .secondaryLabel
    return l
}

import UIKit

/// Lists installed sources; extensions are managed from the toolbar button.
final class BrowseViewController: UITableViewController {
    private var sources: [SourceInfo] = []

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Browse"
        navigationController?.navigationBar.prefersLargeTitles = true
        navigationItem.rightBarButtonItem = UIBarButtonItem(
            title: "Extensions", style: .plain, target: self, action: #selector(openExtensions))
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        sources = core.sources()
        tableView.reloadData()
        loadIcons()
    }

    private func loadIcons() {
        for source in sources {
            Task { @MainActor [weak self] in
                guard await SourceIcons.load(for: source), let self,
                      let row = self.sources.firstIndex(where: { $0.id == source.id }) else { return }
                self.tableView.reconfigureRows(at: [IndexPath(row: row, section: 0)])
            }
        }
    }

    @objc private func openExtensions() {
        navigationController?.pushViewController(ExtensionsViewController(), animated: true)
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { sources.count }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        sources.isEmpty ? "No sources installed. Open Extensions to add one." : nil
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        let s = sources[indexPath.row]
        var config = UIListContentConfiguration.subtitleCell()
        config.text = s.name
        config.secondaryText = "\(s.lang.uppercased()) · \(s.kind) · v\(s.version)"
        config.setSourceIcon(s)
        cell.contentConfiguration = config
        cell.accessoryType = .disclosureIndicator
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        navigationController?.pushViewController(SourceViewController(source: sources[indexPath.row]), animated: true)
    }
}

import UIKit

final class MoreViewController: UITableViewController {
    private enum Row: CaseIterable {
        case categories, updateLibrary, cacheSize, clearCache, about
    }

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "More"
        navigationController?.navigationBar.prefersLargeTitles = true
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        tableView.reloadData()
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { Row.allCases.count }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        var config = UIListContentConfiguration.valueCell()
        cell.accessoryType = .none
        switch Row.allCases[indexPath.row] {
        case .categories:
            config.text = "Categories"; config.image = UIImage(systemName: "folder")
            cell.accessoryType = .disclosureIndicator
        case .updateLibrary:
            config.text = "Update library now"; config.image = UIImage(systemName: "arrow.clockwise")
        case .cacheSize:
            config.text = "Image cache"
            config.secondaryText = ByteCountFormatter.string(fromByteCount: Int64(core.imageCacheSize()), countStyle: .file)
            config.image = UIImage(systemName: "externaldrive")
        case .clearCache:
            config.text = "Clear image cache"; config.image = UIImage(systemName: "trash")
        case .about:
            config.text = "Velvet"
            config.secondaryText = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
            config.image = UIImage(systemName: "info.circle")
        }
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        switch Row.allCases[indexPath.row] {
        case .categories:
            navigationController?.pushViewController(CategoriesViewController(), animated: true)
        case .updateLibrary:
            Task { @MainActor [self] in
                do {
                    let s = try await core.updateLibrary()
                    let alert = UIAlertController(
                        title: "Library updated",
                        message: "\(s.updatedManga) titles checked, \(s.newChapters) new chapters, \(s.failed) failed.",
                        preferredStyle: .alert)
                    alert.addAction(UIAlertAction(title: "OK", style: .default))
                    present(alert, animated: true)
                } catch { showError(error) }
            }
        case .clearCache:
            try? core.clearImageCache()
            imagePipeline.dropMemoryCache()
            tableView.reloadData()
        case .cacheSize, .about:
            break
        }
    }
}

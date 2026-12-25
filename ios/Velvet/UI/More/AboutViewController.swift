import UIKit

/// More -> Velvet: the project's repository, bug reports and the update check.
final class AboutViewController: UITableViewController {
    private enum Row: CaseIterable { case repository, reportBug, checkUpdates }

    private var isChecking = false

    init() { super.init(style: .insetGrouped) }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    static var installedVersion: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0"
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Velvet"
        navigationItem.largeTitleDisplayMode = .never
        tableView.register(UITableViewCell.self, forCellReuseIdentifier: "cell")
    }

    override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { Row.allCases.count }

    override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
        "Version \(Self.installedVersion)"
    }

    override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = tableView.dequeueReusableCell(withIdentifier: "cell", for: indexPath)
        var config = UIListContentConfiguration.cell()
        cell.accessoryView = nil
        switch Row.allCases[indexPath.row] {
        case .repository:
            config.text = "Velvet repository"
            config.image = UIImage(systemName: "chevron.left.forwardslash.chevron.right")
        case .reportBug:
            config.text = "Report a bug"
            config.image = UIImage(systemName: "ladybug")
        case .checkUpdates:
            config.text = "Check for updates"
            config.image = UIImage(systemName: "arrow.down.app")
            if isChecking {
                let spinner = UIActivityIndicatorView(style: .medium)
                spinner.startAnimating()
                cell.accessoryView = spinner
            }
        }
        cell.contentConfiguration = config
        return cell
    }

    override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        tableView.deselectRow(at: indexPath, animated: true)
        switch Row.allCases[indexPath.row] {
        case .repository: UIApplication.shared.open(VelvetProject.repository)
        case .reportBug: UIApplication.shared.open(VelvetProject.newIssue)
        case .checkUpdates: checkForUpdates()
        }
    }

    // MARK: Updates

    private enum CheckError: LocalizedError {
        case rateLimited, http(Int)

        var errorDescription: String? {
            switch self {
            case .rateLimited: return "GitHub limits how often this can be checked. Try again later."
            case .http(let code): return "GitHub answered with error \(code)."
            }
        }
    }

    private static func fetchLatestRelease() async throws -> GitHubRelease? {
        var request = URLRequest(url: VelvetProject.releasesAPI, cachePolicy: .reloadIgnoringLocalCacheData,
                                 timeoutInterval: 20)
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        let (data, response) = try await URLSession.shared.data(for: request)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 403 || status == 429 { throw CheckError.rateLimited }
        guard status == 200 else { throw CheckError.http(status) }
        return GitHubRelease.latest(in: try GitHubRelease.decodeList(data))
    }

    private func checkForUpdates() {
        guard !isChecking else { return }
        isChecking = true
        tableView.reloadData()
        Task { @MainActor [self] in
            defer {
                isChecking = false
                tableView.reloadData()
            }
            do {
                if let release = try await Self.fetchLatestRelease() {
                    navigationController?.pushViewController(
                        ReleaseViewController(release: release, installed: Self.installedVersion), animated: true)
                } else {
                    let alert = UIAlertController(title: "No releases yet",
                                                  message: "Nothing has been published on GitHub so far.",
                                                  preferredStyle: .alert)
                    alert.addAction(UIAlertAction(title: "Open releases page", style: .default) { _ in
                        UIApplication.shared.open(VelvetProject.releases)
                    })
                    alert.addAction(UIAlertAction(title: "OK", style: .cancel))
                    present(alert, animated: true)
                }
            } catch {
                showError(error, title: "Could not check for updates")
            }
        }
    }
}

/// The latest release: its version, changelog and download link.
final class ReleaseViewController: UIViewController {
    private let release: GitHubRelease
    private let installed: String

    init(release: GitHubRelease, installed: String) {
        self.release = release
        self.installed = installed
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        title = "Latest release"
        navigationItem.largeTitleDisplayMode = .never

        let headline = UILabel()
        headline.font = .preferredFont(forTextStyle: .title2)
        headline.adjustsFontForContentSizeCategory = true
        headline.numberOfLines = 0
        headline.text = release.name.flatMap { $0.isEmpty ? nil : $0 } ?? release.tagName

        let status = UILabel()
        status.font = .preferredFont(forTextStyle: .subheadline)
        status.adjustsFontForContentSizeCategory = true
        status.numberOfLines = 0
        let isNewer = release.isNewer(than: installed)
        status.textColor = isNewer ? Theme.accent : .secondaryLabel
        var lines = [isNewer ? "Update available: \(installed) → \(release.version)"
                             : "You are up to date (installed \(installed), latest \(release.version))."]
        if let date = release.publishedAt.flatMap({ ISO8601DateFormatter().date(from: $0) }) {
            lines.append("Published " + DateFormatter.localizedString(from: date, dateStyle: .medium, timeStyle: .none))
        }
        status.text = lines.joined(separator: "\n")

        let changelog = UITextView()
        changelog.isEditable = false
        changelog.dataDetectorTypes = .link
        changelog.font = .preferredFont(forTextStyle: .body)
        changelog.adjustsFontForContentSizeCategory = true
        changelog.textColor = .label
        changelog.backgroundColor = .secondarySystemBackground
        changelog.layer.cornerRadius = 12
        changelog.textContainerInset = UIEdgeInsets(top: 12, left: 8, bottom: 12, right: 8)
        changelog.text = release.changelog

        var buttons: [UIButton] = []
        if let ipa = release.ipa {
            let size = ByteCountFormatter.string(fromByteCount: ipa.size, countStyle: .file)
            buttons.append(button("Download IPA (\(size))", .filled(), ipa.browserDownloadUrl))
            buttons.append(button("Open release page", .plain(), release.htmlUrl))
        } else {
            buttons.append(button("Open release page", .filled(), release.htmlUrl))
        }

        let stack = UIStackView(arrangedSubviews: [headline, status, changelog] + buttons)
        stack.axis = .vertical
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        let guide = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: guide.topAnchor, constant: 16),
            stack.bottomAnchor.constraint(equalTo: guide.bottomAnchor, constant: -12),
            stack.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
        ])
    }

    private func button(_ title: String, _ style: UIButton.Configuration, _ url: URL) -> UIButton {
        var config = style
        config.title = title
        config.buttonSize = .large
        return UIButton(configuration: config, primaryAction: UIAction { _ in UIApplication.shared.open(url) })
    }
}

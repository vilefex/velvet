import UIKit

/// The Downloads tab: a library of the titles that have chapters on the device (or downloads in
/// progress). Tap a card → the title's downloaded chapters → tap a chapter → the regular reader.
final class DownloadsViewController: CoverGridViewController {
    private var manga: [DownloadedManga] = []
    private var timer: Timer?

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Downloads"
        navigationController?.navigationBar.prefersLargeTitles = true
        navigationItem.rightBarButtonItem = UIBarButtonItem(image: UIImage(systemName: "ellipsis.circle"), menu: makeMenu())
        updateQueueButton(active: 0)
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        reload()
        // Progress comes from the core; refresh while the tab is visible.
        timer = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) { [weak self] _ in self?.reload() }
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        timer?.invalidate()
        timer = nil
    }

    private func reload() {
        do {
            manga = try core.downloadsLibrary()
        } catch {
            showError(error)
            return
        }
        let bases = Dictionary(core.sources().map { ($0.id, $0.baseUrl) }, uniquingKeysWith: { first, _ in first })
        apply(items: manga.map { m in
            CoverItem(id: String(m.mangaId), title: m.title, coverURL: m.coverUrl, referer: bases[m.sourceId],
                      badge: Int(m.chaptersDownloaded), subtitle: DownloadPresentation.subtitle(m))
        })
        showMessage(manga.isEmpty ? "Nothing downloaded yet.\nOpen a title and tap the download button next to a chapter; it will appear here and can be read offline." : nil)
        let chapters = manga.reduce(0) { $0 + Int($1.chaptersDownloaded) }
        let bytes = manga.reduce(UInt64(0)) { $0 + $1.bytes }
        navigationItem.prompt = chapters > 0 ? "\(DownloadPresentation.chapters(chapters)) · \(DownloadPresentation.bytes(bytes)) on this device" : nil
        updateQueueButton(active: manga.reduce(0) { $0 + Int($1.chaptersActive) })
    }

    private func updateQueueButton(active: Int) {
        let title = active > 0 ? "Queue (\(active))" : "Queue"
        if navigationItem.leftBarButtonItem?.title != title {
            navigationItem.leftBarButtonItem = UIBarButtonItem(title: title, style: .plain, target: self, action: #selector(openQueue))
        }
    }

    @objc private func openQueue() {
        navigationController?.pushViewController(DownloadQueueViewController(), animated: true)
    }

    override func didSelect(item: CoverItem) {
        guard let id = Int64(item.id) else { return }
        navigationController?.pushViewController(MangaDetailViewController(mangaID: id, downloadsOnly: true), animated: true)
    }

    // MARK: Menu

    private func makeMenu() -> UIMenu {
        func run(_ work: @escaping () throws -> Void) -> UIActionHandler {
            { [weak self] _ in
                do { try work() } catch { self?.showError(error) }
                self?.reload()
            }
        }
        return UIMenu(children: [
            UIAction(title: "Pause all", image: UIImage(systemName: "pause"), handler: run { try core.downloadsPauseAll() }),
            UIAction(title: "Resume all", image: UIImage(systemName: "play"), handler: run { try core.downloadsResumeAll() }),
            UIAction(title: "Retry failed", image: UIImage(systemName: "arrow.clockwise"), handler: run { _ = try core.downloadsRetryFailed() }),
            UIAction(title: "Delete read chapters", image: UIImage(systemName: "eye.slash"), handler: run { _ = try core.downloadsDeleteRead() }),
            UIAction(title: "Delete all downloads", image: UIImage(systemName: "trash"), attributes: .destructive) { [weak self] _ in
                self?.confirm("Delete every downloaded chapter?", button: "Delete all") {
                    do { try core.downloadsDeleteAll() } catch { self?.showError(error) }
                    self?.reload()
                }
            },
        ])
    }

    private func confirm(_ message: String, button: String, _ action: @escaping () -> Void) {
        let alert = UIAlertController(title: message, message: "This removes the offline copies from this device.", preferredStyle: .actionSheet)
        alert.addAction(UIAlertAction(title: button, style: .destructive) { _ in action() })
        alert.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        alert.popoverPresentationController?.barButtonItem = navigationItem.rightBarButtonItem
        present(alert, animated: true)
    }

    // MARK: Card actions

    @objc func collectionView(_ collectionView: UICollectionView, contextMenuConfigurationForItemAt indexPath: IndexPath, point: CGPoint) -> UIContextMenuConfiguration? {
        guard indexPath.item < orderedIDs.count, let id = Int64(orderedIDs[indexPath.item]),
              let entry = manga.first(where: { $0.mangaId == id }) else { return nil }
        return UIContextMenuConfiguration(identifier: nil, previewProvider: nil) { [weak self] _ in
            UIMenu(children: [
                UIAction(title: "Open title page", image: UIImage(systemName: "book")) { _ in
                    self?.navigationController?.pushViewController(MangaDetailViewController(mangaID: id), animated: true)
                },
                UIAction(title: "Delete downloads", image: UIImage(systemName: "trash"), attributes: .destructive) { _ in
                    self?.confirm("Delete all downloads of “\(entry.title)”?", button: "Delete") {
                        do { try core.downloadsDeleteManga(mangaId: id) } catch { self?.showError(error) }
                        self?.reload()
                    }
                },
            ])
        }
    }
}

import UIKit

extension UIViewController {
    /// Opens the reader on a chapter of a stored manga.
    func presentReader(mangaID: Int64, chapterID: Int64) {
        do {
            let chapters = try core.chapters(mangaId: mangaID)
            guard chapters.contains(where: { $0.id == chapterID }) else { return }
            let reader = ReaderViewController(mangaID: mangaID, chapters: chapters, startChapterID: chapterID)
            reader.modalPresentationStyle = .fullScreen
            present(reader, animated: true)
        } catch {
            showError(error)
        }
    }
}

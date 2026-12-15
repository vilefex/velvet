import UIKit

extension UIViewController {
    /// Opens the reader on a chapter of a stored manga.
    func presentReader(mangaID: Int64, chapterID: Int64) {
        do {
            let chapters = try core.chapters(mangaId: mangaID)
            guard chapters.contains(where: { $0.id == chapterID }) else {
                // The list only holds the chosen translator's chapters.
                let alert = UIAlertController(
                    title: "Chapter not in this translation",
                    message: "This chapter belongs to another translator. Choose it with the Translator button on the title page.",
                    preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "OK", style: .default))
                present(alert, animated: true)
                return
            }
            let reader = ReaderViewController(mangaID: mangaID, chapters: chapters, startChapterID: chapterID)
            reader.modalPresentationStyle = .fullScreen
            present(reader, animated: true)
        } catch {
            showError(error)
        }
    }
}

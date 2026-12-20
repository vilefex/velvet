import Foundation

/// How downloads are described in the UI. Kept free of UIKit so it can be unit tested.
enum DownloadPresentation {
    /// 0…1 progress of a chapter (pages fetched / pages in the chapter).
    static func progress(_ item: DownloadItem) -> Float {
        if item.state == .completed { return 1 }
        guard item.pagesTotal > 0 else { return 0 }
        return min(1, Float(item.pagesDone) / Float(item.pagesTotal))
    }

    static func bytes(_ count: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: count), countStyle: .file)
    }

    static func chapters(_ count: Int) -> String {
        count == 1 ? "1 chapter" : "\(count) chapters"
    }

    /// One line for a chapter: its state and, while it runs, how far it is.
    static func status(_ item: DownloadItem) -> String {
        switch item.state {
        case .queued: return "Waiting in the queue"
        case .downloading:
            return item.pagesTotal > 0 ? "Downloading · page \(item.pagesDone) of \(item.pagesTotal)" : "Downloading · preparing"
        case .paused: return item.pagesTotal > 0 ? "Paused · \(item.pagesDone) of \(item.pagesTotal) pages" : "Paused"
        case .failed: return item.error ?? "Download failed"
        case .completed: return "Downloaded · \(bytes(item.bytes))"
        }
    }

    /// Card subtitle in the Downloads library: what is stored and what still needs attention.
    static func subtitle(_ manga: DownloadedManga) -> String {
        var parts: [String] = []
        if manga.chaptersDownloaded > 0 { parts.append(chapters(Int(manga.chaptersDownloaded))) }
        if manga.chaptersActive > 0 { parts.append("\(manga.chaptersActive) downloading") }
        if manga.chaptersFailed > 0 { parts.append("\(manga.chaptersFailed) failed") }
        return parts.joined(separator: " · ")
    }

    static func isActive(_ state: DownloadState) -> Bool {
        state == .queued || state == .downloading || state == .paused
    }

    /// What tapping the download control of a chapter does when no menu is shown.
    enum ChapterAction: Equatable { case download, none }

    static func chapterAction(for state: DownloadState?) -> ChapterAction {
        state == nil ? .download : .none
    }
}

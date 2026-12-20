import XCTest
@testable import Velvet

final class DownloadPresentationTests: XCTestCase {
    private func item(_ state: DownloadState, done: UInt32 = 0, total: UInt32 = 0, error: String? = nil) -> DownloadItem {
        DownloadItem(chapterId: 1, mangaId: 2, mangaTitle: "Title", chapterName: "Chapter 1", chapterNumber: 1, state: state,
                     pagesTotal: total, pagesDone: done, bytes: 2_000_000, error: error, scanlator: nil, dateUpload: 0, read: false)
    }

    func testProgressFollowsPages() {
        XCTAssertEqual(DownloadPresentation.progress(item(.downloading, done: 5, total: 20)), 0.25, accuracy: 0.001)
        XCTAssertEqual(DownloadPresentation.progress(item(.queued)), 0)
        XCTAssertEqual(DownloadPresentation.progress(item(.completed, done: 20, total: 20)), 1)
        XCTAssertEqual(DownloadPresentation.progress(item(.downloading, done: 9, total: 4)), 1) // never above 100 %
    }

    func testStatusLines() {
        XCTAssertEqual(DownloadPresentation.status(item(.queued)), "Waiting in the queue")
        XCTAssertEqual(DownloadPresentation.status(item(.downloading, done: 3, total: 12)), "Downloading · page 3 of 12")
        XCTAssertEqual(DownloadPresentation.status(item(.paused, done: 3, total: 12)), "Paused · 3 of 12 pages")
        XCTAssertEqual(DownloadPresentation.status(item(.failed, error: "No connection to the source.")), "No connection to the source.")
        XCTAssertEqual(DownloadPresentation.status(item(.failed)), "Download failed")
        XCTAssertTrue(DownloadPresentation.status(item(.completed)).hasPrefix("Downloaded · "))
    }

    func testCardSubtitle() {
        func card(_ done: UInt32, _ active: UInt32, _ failed: UInt32) -> DownloadedManga {
            DownloadedManga(mangaId: 1, title: "T", sourceId: "s", sourceName: "S", coverUrl: nil,
                            chaptersDownloaded: done, chaptersActive: active, chaptersFailed: failed, bytes: 0, lastDownloadedAt: 0)
        }
        XCTAssertEqual(DownloadPresentation.subtitle(card(1, 0, 0)), "1 chapter")
        XCTAssertEqual(DownloadPresentation.subtitle(card(12, 2, 0)), "12 chapters · 2 downloading")
        XCTAssertEqual(DownloadPresentation.subtitle(card(0, 0, 1)), "1 failed")
    }

    func testOnlyUntouchedChaptersDownloadOnTap() {
        XCTAssertEqual(DownloadPresentation.chapterAction(for: nil), .download)
        for state in [DownloadState.queued, .downloading, .paused, .failed, .completed] {
            XCTAssertEqual(DownloadPresentation.chapterAction(for: state), .none)
        }
        XCTAssertTrue(DownloadPresentation.isActive(.paused))
        XCTAssertFalse(DownloadPresentation.isActive(.completed))
    }
}

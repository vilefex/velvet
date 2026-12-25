import XCTest
@testable import Velvet

final class ReleaseCheckTests: XCTestCase {
    private func release(_ tag: String, draft: Bool = false, prerelease: Bool = false, body: String = "") -> String {
        """
        {"tag_name":"\(tag)","name":null,"body":"\(body)","html_url":"https://example.com/\(tag)",
         "draft":\(draft),"prerelease":\(prerelease),"published_at":"2026-01-02T03:04:05Z",
         "assets":[{"name":"Velvet-simulator.app.zip","browser_download_url":"https://example.com/sim.zip","size":1},
                   {"name":"Velvet-unsigned.ipa","browser_download_url":"https://example.com/app.ipa","size":2}]}
        """
    }

    private func decode(_ items: [String]) throws -> [GitHubRelease] {
        try GitHubRelease.decodeList(Data("[\(items.joined(separator: ","))]".utf8))
    }

    func testVersionComparison() {
        XCTAssertEqual(GitHubRelease.compare("0.10.0", "0.9.1"), .orderedDescending)
        XCTAssertEqual(GitHubRelease.compare("1.0", "1.0.0"), .orderedSame)
        XCTAssertEqual(GitHubRelease.compare("0.1.0", "0.2"), .orderedAscending)
    }

    func testLatestSkipsDraftsAndPrereleases() throws {
        let list = try decode([release("v0.3.0", draft: true), release("v0.2.0", prerelease: true),
                               release("v0.1.1"), release("v0.1.0")])
        XCTAssertEqual(GitHubRelease.latest(in: list)?.version, "0.1.1")
        XCTAssertEqual(GitHubRelease.latest(in: list)?.ipa?.name, "Velvet-unsigned.ipa")
        XCTAssertNil(GitHubRelease.latest(in: []))
    }

    func testChangelogIsReadable() throws {
        let list = try decode([release("v1.0.0", body: "## What's Changed\\r\\n* **Fix** [link](https://a.b)")])
        XCTAssertEqual(list[0].changelog, "What's Changed\n• Fix link (https://a.b)")
    }
}

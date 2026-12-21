import XCTest
@testable import Velvet

private final class MemorySecrets: SecretStore {
    private var values: [String: String] = [:]
    func get(key: String) -> String? { values[key] }
    func set(key: String, value: String) -> Bool { values[key] = value; return true }
    func remove(key: String) -> Bool { values[key] = nil; return true }
}

final class TrackingAndCoreTests: XCTestCase {
    private func makeCore() throws -> VelvetCore {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let core = try VelvetCore(dataDir: dir.appendingPathComponent("data").path, cacheDir: dir.appendingPathComponent("cache").path)
        core.setSecretStore(store: MemorySecrets())
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        return core
    }

    func testEveryTrackerHasABrandAndALogo() throws {
        let core = try makeCore()
        let services = try core.trackerServices()
        XCTAssertEqual(Set(services.map(\.id)), ["mangabaka", "myanimelist", "anilist", "kitsu", "mangaupdates", "shikimori", "bangumi", "hikka"])
        for s in services {
            let brand = TrackerBrand.brand(for: s.id)
            XCTAssertTrue(TrackerBrand.all.contains { $0.id == s.id }, s.id)
            XCTAssertEqual(brand.logo(side: 40).size, CGSize(width: 40, height: 40))
            // the real logo is bundled - not the neutral placeholder
            XCTAssertNotNil(brand.bundledLogo, "missing logo asset \(brand.assetName)")
        }
    }

    func testKitsuAndMangaUpdatesSignInOnTheirWebsites() throws {
        let core = try makeCore()
        let kitsu = try core.trackerBeginAuth(service: "kitsu")
        XCTAssertEqual(kitsu.url, "https://kitsu.app/")
        XCTAssertTrue(try core.trackerBeginAuth(service: "mangaupdates").url.hasPrefix("https://www.mangaupdates.com/"))
        for s in try core.trackerServices() where ["kitsu", "mangaupdates"].contains(s.id) {
            XCTAssertEqual(s.auth, .webSession)
        }
    }

    func testSessionCookieCandidatesPreferJWTs() {
        func cookie(_ name: String, _ value: String) -> HTTPCookie {
            HTTPCookie(properties: [.name: name, .value: value, .domain: "www.mangaupdates.com", .path: "/"])!
        }
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJ1aWQiOjF9.c2lnbmF0dXJlc2lnbmF0dXJl"
        let found = TrackerWebLoginViewController.sessionTokenCandidates([
            cookie("theme", "dark"),
            cookie("csrf_token", "abcdefghijklmnopqrstuvwxyz"),
            cookie("secure_session", jwt),
        ])
        XCTAssertEqual(found, [jwt, "abcdefghijklmnopqrstuvwxyz"])
    }

    func testSignInNeedsNoUserSuppliedApplicationData() throws {
        let core = try makeCore()
        func service(_ id: String) throws -> TrackerInfo { try core.trackerServices().first { $0.id == id }! }
        // services without an OAuth application work out of the box
        XCTAssertTrue(try service("kitsu").available)
        XCTAssertTrue(try service("mangaupdates").available)
        // Hikka / MangaBaka take over the session of their website, AniList / MyAnimeList register an application
        // for the user's account on their website
        XCTAssertEqual(try service("hikka").auth, .webSession)
        XCTAssertEqual(try service("mangabaka").auth, .webSession)
        XCTAssertTrue(try service("anilist").available)
        XCTAssertTrue(try service("anilist").needsProvisioning)
        XCTAssertNotNil(try service("myanimelist").provisionUrl)
        XCTAssertThrowsError(try core.trackerBeginAuth(service: "anilist"))

        let apps = ["mangabaka", "myanimelist", "anilist", "shikimori", "bangumi", "hikka"].map { TrackerApp(service: $0, clientId: "public-\($0)") }
        core.configureTrackerApps(apps: apps, tokenBroker: "https://broker.example")
        for s in try core.trackerServices() { XCTAssertTrue(s.available, s.id) }

        let request = try core.trackerBeginAuth(service: "myanimelist")
        XCTAssertEqual(request.callbackScheme, "velvet")
        XCTAssertTrue(request.url.hasPrefix("https://myanimelist.net/"))
        XCTAssertTrue(request.url.contains("client_id=public-myanimelist"))
        let components = try XCTUnwrap(URLComponents(string: request.url))
        let state = components.queryItems?.first { $0.name == "state" }?.value
        XCTAssertEqual(state, request.state)
    }

    func testCallbackWithWrongStateIsRejected() async throws {
        let core = try makeCore()
        core.configureTrackerApps(apps: [TrackerApp(service: "anilist", clientId: "17")], tokenBroker: "")
        _ = try core.trackerBeginAuth(service: "anilist")
        do {
            _ = try await core.trackerCompleteAuth(service: "anilist", callbackUrl: "velvet://auth/anilist#access_token=abc&state=forged")
            XCTFail("a forged callback must not sign in")
        } catch {
            XCTAssertTrue("\(error)".lowercased().contains("state"))
        }
        XCTAssertTrue(try core.trackerAccounts(service: nil).isEmpty)
    }

    func testDownloadsLibraryStartsEmptyAndMigrationsRunOnAFreshDatabase() throws {
        let core = try makeCore()
        XCTAssertTrue(try core.downloadsLibrary().isEmpty)
        XCTAssertTrue(try core.mangaDownloads(mangaId: 42).isEmpty)
        XCTAssertTrue(try core.downloadedChapters(mangaId: 42).isEmpty)
        XCTAssertEqual(core.downloadsNetworkRestored(), 0)
        XCTAssertTrue(FileManager.default.fileExists(atPath: core.downloadsDir()))
    }
}

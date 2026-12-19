import Foundation

/// Owns the single Rust core instance. Everything that is not UI lives behind it.
final class AppEnvironment {
    static let shared = AppEnvironment()

    let core: VelvetCore
    let images: ImagePipeline

    private init() {
        let fm = FileManager.default
        let support = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("Velvet", isDirectory: true)
        let caches = fm.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("Velvet", isDirectory: true)
        do {
            try fm.createDirectory(at: support, withIntermediateDirectories: true)
            try fm.createDirectory(at: caches, withIntermediateDirectories: true)
            // The database is not re-downloadable, but must not be uploaded to iCloud twice.
            core = try VelvetCore(dataDir: support.path, cacheDir: caches.path)
        } catch {
            fatalError("Failed to start Velvet core: \(error)")
        }
        images = ImagePipeline(core: core)

        // Credentials go to the Keychain; the core refuses tracker sign-in without a store.
        core.setSecretStore(store: KeychainSecretStore())
        applyBundledTrackerClients()
        // Offline files are large and re-downloadable: keep them out of iCloud / device backups.
        var downloads = URL(fileURLWithPath: core.downloadsDir())
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? downloads.setResourceValues(values)
    }

    /// OAuth application IDs injected at build time (Info.plist `VelvetTrackerClients`, see docs/FEATURES.md).
    /// A client the user entered in the app is never overwritten.
    private func applyBundledTrackerClients() {
        guard let clients = Bundle.main.object(forInfoDictionaryKey: "VelvetTrackerClients") as? [String: [String: String]],
              let services = try? core.trackerServices() else { return }
        for service in services where !service.clientConfigured {
            guard let entry = clients[service.id], let id = entry["id"], !id.isEmpty, !id.hasPrefix("$(") else { continue }
            let secret = entry["secret"].flatMap { $0.hasPrefix("$(") ? nil : $0 } ?? ""
            try? core.trackerSetClient(service: service.id, clientId: id, clientSecret: secret)
        }
    }

    private var launched = false

    /// Called when the first scene appears and whenever the app returns to the foreground.
    func sceneDidBecomeReady() {
        let core = self.core
        core.downloadsResume()                       // continue the offline queue after a restart
        Task.detached(priority: .utility) { _ = await core.trackSyncPending() }
        launched = true
    }
}

var core: VelvetCore { AppEnvironment.shared.core }
var imagePipeline: ImagePipeline { AppEnvironment.shared.images }

/// User defaults wrapper.
enum Preferences {
    private static let d = UserDefaults.standard

    static var readerMode: ReaderMode {
        get { ReaderMode(rawValue: d.integer(forKey: "readerMode")) ?? .pagedRTL }
        set { d.set(newValue.rawValue, forKey: "readerMode") }
    }
    /// Webtoon auto-scroll speed in points per second.
    static var autoScrollSpeed: Double {
        get { let v = d.double(forKey: "autoScrollSpeed"); return v > 0 ? v : 120 }
        set { d.set(newValue, forKey: "autoScrollSpeed") }
    }
    static var repositoryURL: String {
        get { d.string(forKey: "repositoryURL") ?? "" }
        set { d.set(newValue, forKey: "repositoryURL") }
    }
}

enum ReaderMode: Int, CaseIterable {
    case pagedRTL = 0
    case pagedLTR = 1
    case webtoon = 2

    var title: String {
        switch self {
        case .pagedRTL: return "Paged (right to left)"
        case .pagedLTR: return "Paged (left to right)"
        case .webtoon: return "Webtoon"
        }
    }
    var isPaged: Bool { self != .webtoon }
}

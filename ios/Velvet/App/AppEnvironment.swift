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

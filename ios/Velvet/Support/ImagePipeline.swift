import UIKit
import ImageIO

/// Loads images through the Rust cache (network + disk) and decodes them off
/// the main thread, downsampled to the size that is actually shown.
///
/// Decoding with ImageIO thumbnails (`ShouldCacheImmediately`) means the
/// render server never has to decode a full-size bitmap during scrolling,
/// which is what keeps list and reader scrolling at 120 FPS on ProMotion.
final class ImagePipeline {
    struct Request: Hashable {
        let url: String
        let referer: String?
        /// Target width in *pixels*.
        let widthPx: Int
        /// Baked-in rounded corners in pixels (0 = none).
        let cornerPx: Int
    }

    private let core: VelvetCore
    private let memory = NSCache<NSString, UIImage>()
    private let lock = NSLock()
    private var inflight: [Request: Task<UIImage, Error>] = [:]
    private var aspects: [String: CGFloat] = [:]

    init(core: VelvetCore) {
        self.core = core
        memory.totalCostLimit = 256 * 1024 * 1024
        memory.countLimit = 400
    }

    func dropMemoryCache() { memory.removeAllObjects() }

    private func key(_ r: Request) -> NSString { "\(r.url)|\(r.widthPx)|\(r.cornerPx)" as NSString }

    /// Synchronous lookup; use it first to avoid placeholder flashes.
    func cached(_ r: Request) -> UIImage? { memory.object(forKey: key(r)) }

    func cachedAspect(url: String) -> CGFloat? {
        lock.lock(); defer { lock.unlock() }
        return aspects[url]
    }

    private func store(aspect: CGFloat, url: String) {
        lock.lock(); aspects[url] = aspect; lock.unlock()
    }

    func image(_ r: Request) async throws -> UIImage {
        if let hit = cached(r) { return hit }
        let task = taskForRequest(r)
        defer { finish(r) }
        return try await task.value
    }

    /// Joins an in-flight decode or starts a new one. Synchronous on purpose:
    /// locks must not be held across suspension points.
    private func taskForRequest(_ r: Request) -> Task<UIImage, Error> {
        lock.lock()
        defer { lock.unlock() }
        if let existing = inflight[r] { return existing }
        let task = Task.detached(priority: .userInitiated) { [weak self] () -> UIImage in
            guard let self else { throw CancellationError() }
            let path = try await self.core.fetchImage(url: r.url, referer: r.referer)
            guard let image = ImagePipeline.decode(path: path, widthPx: r.widthPx, cornerPx: r.cornerPx) else {
                throw VelvetError.Parse(message: "Undecodable image")
            }
            self.store(aspect: image.size.height / max(image.size.width, 1), url: r.url)
            self.memory.setObject(image, forKey: self.key(r), cost: Int(image.size.width * image.size.height * 4))
            return image
        }
        inflight[r] = task
        return task
    }

    private func finish(_ r: Request) {
        lock.lock()
        inflight[r] = nil
        lock.unlock()
    }

    /// Downloads and decodes ahead of time; errors are swallowed.
    func preload(_ r: Request) {
        guard cached(r) == nil else { return }
        Task(priority: .utility) { _ = try? await image(r) }
    }

    /// Fetches only what is needed to learn the page aspect ratio (webtoon layout).
    func probeAspect(url: String, referer: String?) async -> CGFloat? {
        if let a = cachedAspect(url: url) { return a }
        guard let path = try? await core.fetchImage(url: url, referer: referer) else { return nil }
        guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
              let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any],
              let w = props[kCGImagePropertyPixelWidth] as? CGFloat,
              let h = props[kCGImagePropertyPixelHeight] as? CGFloat, w > 0 else { return nil }
        store(aspect: h / w, url: url)
        return h / w
    }

    // MARK: Decoding

    static func decode(path: String, widthPx: Int, cornerPx: Int) -> UIImage? {
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, options),
              let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any],
              let w = props[kCGImagePropertyPixelWidth] as? CGFloat,
              let h = props[kCGImagePropertyPixelHeight] as? CGFloat, w > 0, h > 0 else { return nil }

        // Scale by width, but never exceed the GPU texture limit on the long side.
        let scale = min(1, CGFloat(widthPx) / w, 16_000 / h)
        let maxPixel = max(w, h) * scale
        let thumbOptions: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: max(1, maxPixel.rounded())
        ]
        guard let cg = CGImageSourceCreateThumbnailAtIndex(src, 0, thumbOptions as CFDictionary) else { return nil }
        let image = UIImage(cgImage: cg, scale: 1, orientation: .up)
        guard cornerPx > 0 else { return image }

        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = false
        let rendered = UIGraphicsImageRenderer(size: image.size, format: format).image { _ in
            let rect = CGRect(origin: .zero, size: image.size)
            UIBezierPath(roundedRect: rect, cornerRadius: CGFloat(cornerPx)).addClip()
            image.draw(in: rect)
        }
        return rendered
    }
}

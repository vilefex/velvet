import UIKit

/// Site icons shown next to source names: the manifest's icon, then the site's own, then a favicon
/// service, and a letter tile while (or if) none of them loads.
@MainActor
enum SourceIcons {
    static let side: CGFloat = 32
    private static var loaded: [String: UIImage] = [:]

    static func image(for source: SourceInfo) -> UIImage {
        loaded[key(source)] ?? placeholder(source.name)
    }

    /// `true` when a real icon became available and the row should be redrawn.
    static func load(for source: SourceInfo) async -> Bool {
        let k = key(source)
        guard loaded[k] == nil else { return false }
        var candidates = [source.iconUrl].compactMap { $0 }
        candidates.append("\(source.baseUrl)/apple-touch-icon.png")
        candidates.append("\(source.baseUrl)/favicon.ico")
        if let host = URL(string: source.baseUrl)?.host {
            candidates.append("https://www.google.com/s2/favicons?sz=128&domain=\(host)")
        }
        let width = Int(side * UIScreen.main.scale)
        for url in candidates {
            let request = ImagePipeline.Request(url: url, referer: source.baseUrl + "/", widthPx: width, cornerPx: 0)
            if let image = try? await imagePipeline.image(request) {
                loaded[k] = image
                return true
            }
        }
        return false
    }

    private static func key(_ source: SourceInfo) -> String { "\(source.id)|\(source.baseUrl)" }

    private static func placeholder(_ name: String) -> UIImage {
        let size = CGSize(width: side, height: side)
        return UIGraphicsImageRenderer(size: size).image { _ in
            Theme.accent.setFill()
            UIBezierPath(roundedRect: CGRect(origin: .zero, size: size), cornerRadius: 7).fill()
            let letter = String(name.prefix(1)).uppercased() as NSString
            let attributes: [NSAttributedString.Key: Any] = [
                .font: UIFont.systemFont(ofSize: 17, weight: .bold), .foregroundColor: UIColor.white,
            ]
            let box = letter.size(withAttributes: attributes)
            letter.draw(at: CGPoint(x: (side - box.width) / 2, y: (side - box.height) / 2), withAttributes: attributes)
        }
    }
}

extension UIListContentConfiguration {
    /// Puts the source's icon to the left of the text.
    @MainActor
    mutating func setSourceIcon(_ source: SourceInfo) {
        image = SourceIcons.image(for: source)
        imageProperties.maximumSize = CGSize(width: SourceIcons.side, height: SourceIcons.side)
        imageProperties.reservedLayoutSize = CGSize(width: SourceIcons.side, height: SourceIcons.side)
        imageProperties.cornerRadius = 7
    }
}

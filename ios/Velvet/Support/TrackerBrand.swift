import UIKit

/// Name, tagline and logo of a tracker. The logos are the services' own application icons, bundled in
/// `Resources/TrackerLogos.xcassets` (one image set `TrackerLogo-<service id>` per service), so they
/// render offline and identically on iPhone and iPad. If an image cannot be loaded a neutral placeholder
/// is drawn instead - never initials.
struct TrackerBrand {
    let id: String
    let tagline: String

    static let all: [TrackerBrand] = [
        TrackerBrand(id: "mangabaka", tagline: "Manga database"),
        TrackerBrand(id: "myanimelist", tagline: "Anime & manga lists"),
        TrackerBrand(id: "anilist", tagline: "Anime & manga lists"),
        TrackerBrand(id: "kitsu", tagline: "Anime & manga lists"),
        TrackerBrand(id: "mangaupdates", tagline: "Manga releases & lists"),
        TrackerBrand(id: "shikimori", tagline: "Russian anime & manga lists"),
        TrackerBrand(id: "bangumi", tagline: "Bangumi 番组计划"),
        TrackerBrand(id: "hikka", tagline: "Ukrainian anime & manga lists"),
    ]

    static func brand(for id: String) -> TrackerBrand {
        all.first { $0.id == id } ?? TrackerBrand(id: id, tagline: "")
    }

    /// Name of the bundled image set.
    var assetName: String { "TrackerLogo-\(id)" }

    /// The bundled logo, `nil` when the asset is missing.
    var bundledLogo: UIImage? {
        UIImage(named: assetName, in: Bundle(for: TrackerBrandBundleToken.self), compatibleWith: nil)
    }

    /// Logo scaled to a `side` x `side` rounded square. The image keeps its proportions (aspect fit on a
    /// neutral backing) and is clipped to the usual app-icon corner radius.
    func logo(side: CGFloat = 40) -> UIImage {
        let size = CGSize(width: side, height: side)
        let image = bundledLogo
        return UIGraphicsImageRenderer(size: size).image { _ in
            let rect = CGRect(origin: .zero, size: size)
            let clip = UIBezierPath(roundedRect: rect, cornerRadius: side * 0.22)
            clip.addClip()
            guard let image, image.size.width > 0, image.size.height > 0 else {
                Self.drawPlaceholder(in: rect)
                return
            }
            UIColor.secondarySystemFill.setFill()
            clip.fill()
            let scale = min(side / image.size.width, side / image.size.height)
            let drawn = CGSize(width: image.size.width * scale, height: image.size.height * scale)
            image.draw(in: CGRect(x: (side - drawn.width) / 2, y: (side - drawn.height) / 2,
                                  width: drawn.width, height: drawn.height))
        }
    }

    /// Neutral stand-in: grey square with a link glyph (clipped to the rounded rect by the caller).
    private static func drawPlaceholder(in rect: CGRect) {
        UIColor.tertiarySystemFill.setFill()
        UIBezierPath(rect: rect).fill()
        let config = UIImage.SymbolConfiguration(pointSize: rect.width * 0.46, weight: .semibold)
        guard let symbol = UIImage(systemName: "link", withConfiguration: config)?
            .withTintColor(.secondaryLabel, renderingMode: .alwaysOriginal) else { return }
        symbol.draw(at: CGPoint(x: rect.midX - symbol.size.width / 2, y: rect.midY - symbol.size.height / 2))
    }
}

/// Anchor for `Bundle(for:)` (a struct has no bundle of its own).
private final class TrackerBrandBundleToken {}

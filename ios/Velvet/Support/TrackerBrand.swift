import UIKit

/// Name, colour and glyph used for a tracker in lists. The marks are drawn in code (service colour +
/// initials) so Velvet does not bundle the services' trademarked logo files.
struct TrackerBrand {
    let id: String
    let color: UIColor
    let glyph: String
    let tagline: String

    static let all: [TrackerBrand] = [
        TrackerBrand(id: "mangabaka", color: UIColor(red: 0.95, green: 0.45, blue: 0.20, alpha: 1), glyph: "MB", tagline: "Manga database"),
        TrackerBrand(id: "myanimelist", color: UIColor(red: 0.18, green: 0.32, blue: 0.64, alpha: 1), glyph: "MAL", tagline: "Anime & manga lists"),
        TrackerBrand(id: "anilist", color: UIColor(red: 0.09, green: 0.66, blue: 0.93, alpha: 1), glyph: "AL", tagline: "Anime & manga lists"),
        TrackerBrand(id: "kitsu", color: UIColor(red: 0.95, green: 0.38, blue: 0.27, alpha: 1), glyph: "K", tagline: "Anime & manga lists"),
        TrackerBrand(id: "mangaupdates", color: UIColor(red: 0.85, green: 0.55, blue: 0.10, alpha: 1), glyph: "MU", tagline: "Manga releases & lists"),
        TrackerBrand(id: "shikimori", color: UIColor(red: 0.20, green: 0.22, blue: 0.27, alpha: 1), glyph: "S", tagline: "Russian anime & manga lists"),
        TrackerBrand(id: "bangumi", color: UIColor(red: 0.94, green: 0.36, blue: 0.55, alpha: 1), glyph: "B", tagline: "Bangumi 番组计划"),
        TrackerBrand(id: "hikka", color: UIColor(red: 0.45, green: 0.30, blue: 0.85, alpha: 1), glyph: "H", tagline: "Ukrainian anime & manga lists"),
    ]

    static func brand(for id: String) -> TrackerBrand {
        all.first { $0.id == id }
            ?? TrackerBrand(id: id, color: Theme.accent, glyph: String(id.prefix(1)).uppercased(), tagline: "")
    }

    /// Rounded square with the service colour and its initials.
    func logo(side: CGFloat = 40) -> UIImage {
        let size = CGSize(width: side, height: side)
        return UIGraphicsImageRenderer(size: size).image { ctx in
            let rect = CGRect(origin: .zero, size: size)
            color.setFill()
            UIBezierPath(roundedRect: rect, cornerRadius: side * 0.24).fill()
            let font = UIFont.systemFont(ofSize: side * (glyph.count > 2 ? 0.30 : 0.40), weight: .heavy)
            let attrs: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: UIColor.white]
            let text = glyph as NSString
            let textSize = text.size(withAttributes: attrs)
            text.draw(at: CGPoint(x: (side - textSize.width) / 2, y: (side - textSize.height) / 2), withAttributes: attrs)
        }
    }
}

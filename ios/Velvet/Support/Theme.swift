import UIKit

enum Theme {
    static let accent = UIColor(red: 0.62, green: 0.25, blue: 0.86, alpha: 1)
    static let coverAspect: CGFloat = 1.5
}

extension UIViewController {
    func showError(_ error: Error, title: String = "Something went wrong") {
        let alert = UIAlertController(title: title, message: error.localizedDescriptionForUser, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }
}

extension Error {
    /// UniFFI flat errors carry their message as an associated value.
    var localizedDescriptionForUser: String {
        if let e = self as? VelvetError {
            switch e {
            case .Network(let m), .Parse(let m), .Database(let m), .Extension(let m), .NotFound(let m), .Io(let m):
                return m
            }
        }
        return localizedDescription
    }
}

enum Formatters {
    static let relative: RelativeDateTimeFormatter = {
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .short
        return f
    }()

    static func relativeDate(millis: Int64) -> String {
        guard millis > 0 else { return "" }
        return relative.localizedString(for: Date(timeIntervalSince1970: TimeInterval(millis) / 1000), relativeTo: Date())
    }

    static func chapterNumber(_ n: Double) -> String {
        n == n.rounded() ? String(Int(n)) : String(n)
    }
}

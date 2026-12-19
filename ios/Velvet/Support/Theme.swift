import UIKit

enum Theme {
    static let accent = UIColor(red: 0.62, green: 0.25, blue: 0.86, alpha: 1)
    /// Covers are 2:3 (width : height) like in Mihon; every cover view derives its height from this.
    static let coverAspect: CGFloat = 3.0 / 2.0
}

extension UIViewController {
    func showError(_ error: Error, title: String = "Something went wrong") {
        let alert = UIAlertController(title: title, message: error.localizedDescriptionForUser, preferredStyle: .alert)
        if let url = error.verifyURL {
            // The site sits behind an anti-bot check that only a real browser can pass.
            alert.addAction(UIAlertAction(title: "Open browser", style: .default) { [weak self] _ in
                self?.presentWebVerify(url)
            })
        }
        alert.addAction(UIAlertAction(title: "OK", style: .default))
        present(alert, animated: true)
    }

    /// Opens the in-app browser so the user can pass a site's anti-bot check once.
    func presentWebVerify(_ url: URL) {
        let nav = UINavigationController(rootViewController: WebVerifyViewController(url: url))
        nav.modalPresentationStyle = .pageSheet
        present(nav, animated: true)
    }
}

extension Error {
    /// The message without the `[[verify:URL]]` marker extensions append for anti-bot pages.
    var localizedDescriptionForUser: String {
        rawUserMessage
            .replacingOccurrences(of: "\\s*\\[\\[verify:[^\\]]*\\]\\]", with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Set when an extension asked for a browser check (`[[verify:https://site/]]`).
    var verifyURL: URL? {
        let text = rawUserMessage
        guard let start = text.range(of: "[[verify:"),
              let end = text.range(of: "]]", range: start.upperBound..<text.endIndex) else { return nil }
        return URL(string: String(text[start.upperBound..<end.lowerBound]))
    }

    /// UniFFI flat errors carry their message as an associated value.
    private var rawUserMessage: String {
        if let e = self as? VelvetError {
            switch e {
            case .Network(let m), .Parse(let m), .Database(let m), .Extension(let m), .NotFound(let m), .Io(let m),
                 .Auth(let m), .Busy(let m), .Backup(let m):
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

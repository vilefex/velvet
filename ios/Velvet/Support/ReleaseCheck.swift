import Foundation

/// Velvet's own project pages and the "is there a newer release?" request to GitHub.
enum VelvetProject {
    static let repository = URL(string: "https://github.com/vilefex/velvet")!
    static let newIssue = URL(string: "https://github.com/vilefex/velvet/issues/new")!
    static let releases = URL(string: "https://github.com/vilefex/velvet/releases")!
    static let releasesAPI = URL(string: "https://api.github.com/repos/vilefex/velvet/releases?per_page=30")!
}

struct GitHubRelease: Decodable {
    struct Asset: Decodable {
        let name: String
        let browserDownloadUrl: URL
        let size: Int64
    }

    let tagName: String
    let name: String?
    let body: String?
    let htmlUrl: URL
    let draft: Bool
    let prerelease: Bool
    let publishedAt: String?
    let assets: [Asset]

    /// The installable build: CI attaches `Velvet-unsigned.ipa` next to simulator and framework archives.
    var ipa: Asset? {
        assets.first { $0.name.lowercased().hasSuffix(".ipa") }
    }

    /// "v1.2.0" -> "1.2.0"
    var version: String {
        tagName.first == "v" || tagName.first == "V" ? String(tagName.dropFirst()) : tagName
    }

    func isNewer(than installed: String) -> Bool {
        Self.compare(version, installed) == .orderedDescending
    }

    /// Compares dotted versions number by number; missing parts count as zero, a "-beta" suffix is ignored.
    static func compare(_ a: String, _ b: String) -> ComparisonResult {
        func parts(_ v: String) -> [Int] {
            let core = v.split(separator: "-").first.map(String.init) ?? v
            return core.split(separator: ".").map { Int($0) ?? 0 }
        }
        let x = parts(a), y = parts(b)
        for i in 0..<max(x.count, y.count) {
            let l = i < x.count ? x[i] : 0
            let r = i < y.count ? y[i] : 0
            if l != r { return l < r ? .orderedAscending : .orderedDescending }
        }
        return .orderedSame
    }

    /// The release notes as readable plain text (GitHub sends Markdown).
    var changelog: String {
        let text = (body ?? "")
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "<!--[\\s\\S]*?-->", with: "", options: .regularExpression)
        let lines = text.components(separatedBy: "\n").map { line -> String in
            line.replacingOccurrences(of: "^\\s{0,3}#{1,6}\\s+", with: "", options: .regularExpression)
                .replacingOccurrences(of: "^(\\s*)[*+-]\\s+", with: "$1• ", options: .regularExpression)
                .replacingOccurrences(of: "\\[([^\\]]+)\\]\\(([^)\\s]+)\\)", with: "$1 ($2)", options: .regularExpression)
                .replacingOccurrences(of: "**", with: "")
                .replacingOccurrences(of: "`", with: "")
        }
        let result = lines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        return result.isEmpty ? "This release has no changelog." : result
    }

    static func decodeList(_ data: Data) throws -> [GitHubRelease] {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode([GitHubRelease].self, from: data)
    }

    /// The newest published release; a pre-release only when there is nothing else.
    static func latest(in list: [GitHubRelease]) -> GitHubRelease? {
        let published = list.filter { !$0.draft }
        let stable = published.filter { !$0.prerelease }
        return (stable.isEmpty ? published : stable)
            .max { compare($0.version, $1.version) == .orderedAscending }
    }
}

import UIKit

/// Row with a small cover, a title and two detail lines (history, updates).
final class ListCell: UITableViewCell {
    static let reuseID = "ListCell"
    private let thumb = UIImageView()
    private let titleLabel = UILabel()
    private let subtitleLabel = UILabel()
    private let trailingLabel = UILabel()
    private var loadTask: Task<Void, Never>?
    private var currentURL: String?

    override init(style: UITableViewCell.CellStyle, reuseIdentifier: String?) {
        super.init(style: style, reuseIdentifier: reuseIdentifier)
        thumb.contentMode = .scaleAspectFill
        thumb.clipsToBounds = true
        thumb.layer.cornerRadius = 6
        thumb.layer.cornerCurve = .continuous
        thumb.backgroundColor = .secondarySystemFill
        titleLabel.font = .systemFont(ofSize: 16, weight: .semibold)
        titleLabel.numberOfLines = 2
        subtitleLabel.font = .systemFont(ofSize: 14)
        subtitleLabel.textColor = .secondaryLabel
        trailingLabel.font = .systemFont(ofSize: 12)
        trailingLabel.textColor = .tertiaryLabel
        trailingLabel.textAlignment = .right
        [thumb, titleLabel, subtitleLabel, trailingLabel].forEach { contentView.addSubview($0) }
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        let b = contentView.bounds
        let h = b.height - 16
        thumb.frame = CGRect(x: 16, y: 8, width: h / 1.5, height: h)
        let trailingW: CGFloat = 70
        trailingLabel.frame = CGRect(x: b.width - trailingW - 12, y: 12, width: trailingW, height: 16)
        let x = thumb.frame.maxX + 12
        let w = b.width - x - trailingW - 16
        titleLabel.frame = CGRect(x: x, y: 10, width: w, height: ceil(titleLabel.sizeThatFits(CGSize(width: w, height: 60)).height))
        subtitleLabel.frame = CGRect(x: x, y: titleLabel.frame.maxY + 2, width: b.width - x - 16, height: 18)
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        loadTask?.cancel()
        currentURL = nil
        thumb.image = nil
    }

    func configure(title: String, subtitle: String, trailing: String, coverURL: String?, dimmed: Bool = false) {
        titleLabel.text = title
        subtitleLabel.text = subtitle
        trailingLabel.text = trailing
        contentView.alpha = dimmed ? 0.5 : 1
        setNeedsLayout()
        guard let url = coverURL else { return }
        currentURL = url
        let request = CoverCell.request(url: url, referer: nil, width: 60)
        if let hit = imagePipeline.cached(request) { thumb.image = hit; return }
        loadTask = Task { [weak self] in
            guard let image = try? await imagePipeline.image(request), !Task.isCancelled else { return }
            await MainActor.run {
                guard let self, self.currentURL == url else { return }
                self.thumb.image = image
            }
        }
    }
}

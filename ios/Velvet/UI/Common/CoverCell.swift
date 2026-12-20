import UIKit

/// Value shown in a cover grid.
struct CoverItem: Hashable {
    let id: String
    let title: String
    let coverURL: String?
    let referer: String?
    let badge: Int
    /// Optional second line under the title (e.g. "12 chapters" in Downloads).
    var subtitle: String? = nil
}

/// Cover cell with manual layout (no Auto Layout) to keep cell configuration
/// and scrolling cheap.
final class CoverCell: UICollectionViewCell {
    static let reuseID = "CoverCell"

    private let imageView = UIImageView()
    private let gradient = CAGradientLayer()
    private let titleLabel = UILabel()
    private let subtitleLabel = UILabel()
    private let badgeLabel = UILabel()
    private var loadTask: Task<Void, Never>?
    private var currentURL: String?

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.backgroundColor = .secondarySystemFill
        contentView.layer.cornerRadius = 8
        contentView.layer.cornerCurve = .continuous
        contentView.clipsToBounds = true

        imageView.contentMode = .scaleAspectFill
        imageView.clipsToBounds = true
        contentView.addSubview(imageView)

        gradient.colors = [UIColor.clear.cgColor, UIColor.black.withAlphaComponent(0.75).cgColor]
        gradient.locations = [0.0, 1.0]
        contentView.layer.addSublayer(gradient)

        titleLabel.font = .systemFont(ofSize: 13, weight: .semibold)
        titleLabel.textColor = .white
        titleLabel.numberOfLines = 2
        contentView.addSubview(titleLabel)

        subtitleLabel.font = .systemFont(ofSize: 11, weight: .medium)
        subtitleLabel.textColor = UIColor.white.withAlphaComponent(0.85)
        subtitleLabel.numberOfLines = 1
        contentView.addSubview(subtitleLabel)

        badgeLabel.font = .systemFont(ofSize: 11, weight: .bold)
        badgeLabel.textColor = .white
        badgeLabel.backgroundColor = Theme.accent
        badgeLabel.textAlignment = .center
        badgeLabel.layer.cornerRadius = 4
        badgeLabel.layer.masksToBounds = true
        contentView.addSubview(badgeLabel)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        let b = contentView.bounds
        imageView.frame = b
        let titleHeight = ceil(titleLabel.sizeThatFits(CGSize(width: b.width - 12, height: .greatestFiniteMagnitude)).height)
        let subtitleHeight: CGFloat = subtitleLabel.isHidden ? 0 : 16
        let gradientHeight = min(b.height, titleHeight + subtitleHeight + 40)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        gradient.frame = CGRect(x: 0, y: b.height - gradientHeight, width: b.width, height: gradientHeight)
        CATransaction.commit()
        titleLabel.frame = CGRect(x: 6, y: b.height - titleHeight - subtitleHeight - 6, width: b.width - 12, height: titleHeight)
        subtitleLabel.frame = CGRect(x: 6, y: b.height - subtitleHeight - 6, width: b.width - 12, height: subtitleHeight)
        if !badgeLabel.isHidden {
            let w = max(20, ceil(badgeLabel.intrinsicContentSize.width) + 10)
            badgeLabel.frame = CGRect(x: 6, y: 6, width: w, height: 18)
        }
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        loadTask?.cancel()
        loadTask = nil
        currentURL = nil
        imageView.image = nil
    }

    func configure(with item: CoverItem) {
        titleLabel.text = item.title
        subtitleLabel.text = item.subtitle
        subtitleLabel.isHidden = item.subtitle == nil
        badgeLabel.isHidden = item.badge <= 0
        badgeLabel.text = item.badge > 0 ? "\(item.badge)" : nil
        setNeedsLayout()

        guard let url = item.coverURL else { imageView.image = nil; return }
        currentURL = url
        let request = CoverCell.request(url: url, referer: item.referer, width: bounds.width)
        if let hit = imagePipeline.cached(request) {
            imageView.image = hit
            return
        }
        imageView.image = nil
        loadTask?.cancel()
        loadTask = Task { [weak self] in
            guard let image = try? await imagePipeline.image(request), !Task.isCancelled else { return }
            await MainActor.run {
                guard let self, self.currentURL == url else { return }
                self.imageView.image = image
            }
        }
    }

    static func request(url: String, referer: String?, width: CGFloat) -> ImagePipeline.Request {
        let scale = UIScreen.main.scale
        let w = max(width, 100)
        return ImagePipeline.Request(url: url, referer: referer, widthPx: Int(w * scale), cornerPx: 0)
    }
}

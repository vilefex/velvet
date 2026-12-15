import UIKit

/// One page of a chapter. In paged mode it supports pinch / double-tap zoom;
/// in webtoon mode it simply fills the (aspect-sized) cell.
final class ReaderPageCell: UICollectionViewCell, UIScrollViewDelegate {
    static let reuseID = "ReaderPageCell"

    private let scrollView = UIScrollView()
    private let imageView = UIImageView()
    private let spinner = UIActivityIndicatorView(style: .large)
    private let retryButton = UIButton(type: .system)
    private var task: Task<Void, Never>?
    private var request: ImagePipeline.Request?
    private var onAspect: ((CGFloat) -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.backgroundColor = .black

        scrollView.delegate = self
        scrollView.showsVerticalScrollIndicator = false
        scrollView.showsHorizontalScrollIndicator = false
        scrollView.contentInsetAdjustmentBehavior = .never
        scrollView.bouncesZoom = true
        contentView.addSubview(scrollView)

        imageView.contentMode = .scaleAspectFit
        imageView.backgroundColor = .black
        scrollView.addSubview(imageView)

        spinner.color = .white
        spinner.hidesWhenStopped = true
        contentView.addSubview(spinner)

        retryButton.setTitle("Failed to load · Tap to retry", for: .normal)
        retryButton.setTitleColor(.white, for: .normal)
        retryButton.isHidden = true
        retryButton.addTarget(self, action: #selector(retry), for: .touchUpInside)
        contentView.addSubview(retryButton)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        if scrollView.zoomScale == 1 {
            scrollView.frame = contentView.bounds
            imageView.frame = scrollView.bounds
            scrollView.contentSize = scrollView.bounds.size
        }
        spinner.center = CGPoint(x: contentView.bounds.midX, y: min(contentView.bounds.midY, 240))
        retryButton.sizeToFit()
        retryButton.center = spinner.center
    }

    override func prepareForReuse() {
        super.prepareForReuse()
        task?.cancel()
        task = nil
        request = nil
        scrollView.zoomScale = 1
        imageView.image = nil
        retryButton.isHidden = true
        spinner.stopAnimating()
    }

    func configure(request: ImagePipeline.Request, zoomable: Bool, onAspect: @escaping (CGFloat) -> Void) {
        self.request = request
        self.onAspect = onAspect
        scrollView.minimumZoomScale = 1
        scrollView.maximumZoomScale = zoomable ? 4 : 1
        scrollView.isScrollEnabled = zoomable
        imageView.contentMode = zoomable ? .scaleAspectFit : .scaleToFill
        start()
    }

    @objc private func retry() { start() }

    private func start() {
        guard let request else { return }
        task?.cancel()
        retryButton.isHidden = true
        if let hit = imagePipeline.cached(request) {
            imageView.image = hit
            spinner.stopAnimating()
            return
        }
        imageView.image = nil
        spinner.startAnimating()
        task = Task { [weak self] in
            do {
                let image = try await imagePipeline.image(request)
                guard !Task.isCancelled else { return }
                await MainActor.run {
                    guard let self, self.request == request else { return }
                    self.spinner.stopAnimating()
                    self.imageView.image = image
                    self.onAspect?(image.size.height / max(image.size.width, 1))
                }
            } catch {
                guard !Task.isCancelled else { return }
                await MainActor.run {
                    guard let self, self.request == request else { return }
                    self.spinner.stopAnimating()
                    self.retryButton.isHidden = false
                    self.setNeedsLayout()
                }
            }
        }
    }

    // MARK: Zoom

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { imageView }

    func toggleZoom(at point: CGPoint) {
        guard scrollView.maximumZoomScale > 1 else { return }
        if scrollView.zoomScale > 1.01 {
            scrollView.setZoomScale(1, animated: true)
        } else {
            let target: CGFloat = 2.5
            let size = CGSize(width: scrollView.bounds.width / target, height: scrollView.bounds.height / target)
            let p = convert(point, to: imageView)
            scrollView.zoom(to: CGRect(x: p.x - size.width / 2, y: p.y - size.height / 2, width: size.width, height: size.height), animated: true)
        }
    }
}

/// Shown after the last page: previous / next chapter navigation.
final class ReaderEndCell: UICollectionViewCell {
    static let reuseID = "ReaderEndCell"

    private let label = UILabel()
    private let nextButton = UIButton(type: .system)
    private let previousButton = UIButton(type: .system)
    var onNext: (() -> Void)?
    var onPrevious: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        contentView.backgroundColor = .black
        label.textColor = .white
        label.numberOfLines = 0
        label.textAlignment = .center
        label.font = .systemFont(ofSize: 17, weight: .semibold)
        nextButton.addTarget(self, action: #selector(nextTapped), for: .touchUpInside)
        previousButton.addTarget(self, action: #selector(previousTapped), for: .touchUpInside)
        for b in [nextButton, previousButton] {
            b.backgroundColor = Theme.accent
            b.setTitleColor(.white, for: .normal)
            b.layer.cornerRadius = 12
            b.layer.cornerCurve = .continuous
            b.titleLabel?.font = .systemFont(ofSize: 16, weight: .semibold)
            b.titleLabel?.numberOfLines = 2
            b.titleLabel?.textAlignment = .center
        }
        [label, nextButton, previousButton].forEach { contentView.addSubview($0) }
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    @objc private func nextTapped() { onNext?() }
    @objc private func previousTapped() { onPrevious?() }

    func configure(finished: String, next: String?, previous: String?) {
        label.text = "Finished\n\(finished)"
        nextButton.isHidden = next == nil
        nextButton.setTitle(next.map { "Next: \($0)" }, for: .normal)
        previousButton.isHidden = previous == nil
        previousButton.setTitle(previous.map { "Previous: \($0)" }, for: .normal)
        if next == nil { label.text = "Finished\n\(finished)\n\nThere is no next chapter." }
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let b = contentView.bounds
        let w = min(b.width - 48, 360)
        let x = (b.width - w) / 2
        let lh = ceil(label.sizeThatFits(CGSize(width: w, height: .greatestFiniteMagnitude)).height)
        var y = max(60, (b.height - (lh + 150)) / 2)
        label.frame = CGRect(x: x, y: y, width: w, height: lh)
        y += lh + 24
        if !nextButton.isHidden { nextButton.frame = CGRect(x: x, y: y, width: w, height: 52); y += 64 }
        if !previousButton.isHidden { previousButton.frame = CGRect(x: x, y: y, width: w, height: 52) }
    }
}

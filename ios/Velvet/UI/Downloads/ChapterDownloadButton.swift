import UIKit

/// The download control next to a chapter: tap to download, then it shows the state of the chapter
/// (queued, progress ring while downloading, paused, failed, downloaded) and its menu offers the
/// actions that make sense in that state. Used by the title page and the Downloads screens.
final class ChapterDownloadButton: UIButton {
    enum Action { case download, pause, resume, retry, cancel, delete }

    private let track = CAShapeLayer()
    private let ring = CAShapeLayer()
    private var handler: ((Action) -> Void)?
    private var idleTap: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: CGRect(x: 0, y: 0, width: 36, height: 36))
        let path = UIBezierPath(arcCenter: CGPoint(x: 18, y: 18), radius: 13, startAngle: -.pi / 2, endAngle: 1.5 * .pi, clockwise: true).cgPath
        for layer in [track, ring] {
            layer.path = path
            layer.fillColor = UIColor.clear.cgColor
            layer.lineWidth = 2.5
            layer.lineCap = .round
            layer.frame = bounds
            self.layer.addSublayer(layer)
        }
        track.strokeColor = UIColor.tertiarySystemFill.cgColor
        ring.strokeColor = Theme.accent.cgColor
        ring.strokeEnd = 0
        addAction(UIAction { [weak self] _ in self?.idleTap?() }, for: .touchUpInside)
        accessibilityTraits = .button
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override var intrinsicContentSize: CGSize { CGSize(width: 36, height: 36) }

    /// - Parameters:
    ///   - item: the chapter's download, `nil` when it was never queued.
    ///   - handler: receives the chosen action.
    func configure(item: DownloadItem?, handler: @escaping (Action) -> Void) {
        self.handler = handler
        var symbol: String
        var tint: UIColor = .secondaryLabel
        var showRing = false
        var progress: Float = 0
        var actions: [UIMenuElement] = []
        let act = { (title: String, image: String, action: Action, destructive: Bool) -> UIAction in
            UIAction(title: title, image: UIImage(systemName: image), attributes: destructive ? .destructive : []) { [weak self] _ in
                self?.handler?(action)
            }
        }
        switch item?.state {
        case nil:
            symbol = "arrow.down.circle"
            tint = Theme.accent
            accessibilityLabel = "Download chapter"
        case .queued?:
            symbol = "clock"
            actions = [act("Cancel download", "xmark.circle", .cancel, true)]
            accessibilityLabel = "Queued"
        case .downloading?:
            symbol = "pause.fill"
            showRing = true
            progress = max(0.04, item.map(DownloadPresentation.progress) ?? 0)
            actions = [act("Pause", "pause.circle", .pause, false), act("Cancel download", "xmark.circle", .cancel, true)]
            accessibilityLabel = "Downloading"
        case .paused?:
            symbol = "play.fill"
            showRing = true
            progress = item.map(DownloadPresentation.progress) ?? 0
            actions = [act("Resume", "play.circle", .resume, false), act("Cancel download", "xmark.circle", .cancel, true)]
            accessibilityLabel = "Paused"
        case .failed?:
            symbol = "arrow.clockwise.circle.fill"
            tint = .systemRed
            actions = [act("Retry download", "arrow.clockwise", .retry, false), act("Remove", "trash", .cancel, true)]
            accessibilityLabel = "Download failed"
        case .completed?:
            symbol = "checkmark.circle.fill"
            tint = .systemGreen
            actions = [act("Delete download", "trash", .delete, true)]
            accessibilityLabel = "Downloaded"
        }
        let size: CGFloat = showRing ? 12 : 22
        setImage(UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: size, weight: .semibold)), for: .normal)
        tintColor = tint
        ring.isHidden = !showRing
        track.isHidden = !showRing
        ring.strokeEnd = CGFloat(progress)
        if actions.isEmpty {
            menu = nil
            showsMenuAsPrimaryAction = false
            idleTap = { [weak self] in self?.handler?(.download) }
        } else {
            menu = UIMenu(children: actions)
            showsMenuAsPrimaryAction = true
            idleTap = nil
        }
    }
}

extension ChapterDownloadButton.Action {
    /// Runs the action on the core.
    func perform(chapterID: Int64) throws {
        switch self {
        case .download: _ = try core.downloadChapters(chapterIds: [chapterID])
        case .pause: try core.downloadPause(chapterId: chapterID)
        case .resume, .retry: try core.downloadResume(chapterId: chapterID)
        case .cancel: try core.downloadCancel(chapterId: chapterID)
        case .delete: try core.downloadDelete(chapterId: chapterID)
        }
    }
}

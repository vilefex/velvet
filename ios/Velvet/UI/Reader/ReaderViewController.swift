import UIKit

/// Full-screen reader: paged (LTR / RTL, with zoom) and continuous webtoon mode.
///
/// Performance notes
/// * one `UICollectionView`, cells are reused and never use Auto Layout
/// * images are decoded off-main, downsampled to the display width (ImagePipeline)
/// * `UICollectionViewDataSourcePrefetching` decodes pages before they appear
/// * webtoon heights are probed ahead of time so the layout rarely jumps
/// * auto-scroll runs on a `CADisplayLink` requesting up to 120 Hz
final class ReaderViewController: UIViewController {
    private let mangaID: Int64
    private let chapters: [StoredChapter]   // newest first, as stored
    private var chapterIndex: Int
    private var mode: ReaderMode = Preferences.readerMode

    private var pages: [PageInfo] = []
    private var referer: String?
    private var currentPage = 0
    private var loadedChapterToken = 0

    private var collectionView: UICollectionView!
    private var usedAspects: [Int: CGFloat] = [:]
    private var probing = Set<Int>()
    private var prefetchedUpTo = -1

    // Overlay
    private let topBar = UIVisualEffectView(effect: UIBlurEffect(style: .systemChromeMaterialDark))
    private let bottomBar = UIVisualEffectView(effect: UIBlurEffect(style: .systemChromeMaterialDark))
    private let closeButton = UIButton(type: .system)
    private let titleLabel = UILabel()
    private let pageLabel = UILabel()
    private let slider = UISlider()
    private let previousChapterButton = UIButton(type: .system)
    private let nextChapterButton = UIButton(type: .system)
    private let settingsButton = UIButton(type: .system)
    private let loadingSpinner = UIActivityIndicatorView(style: .large)
    private var overlayVisible = false

    private var singleTap: UITapGestureRecognizer!
    private var doubleTap: UITapGestureRecognizer!

    // Auto-scroll
    private var displayLink: CADisplayLink?
    private var autoScrollY: CGFloat = 0
    private var isAutoScrolling: Bool { displayLink != nil }

    init(mangaID: Int64, chapters: [StoredChapter], startChapterID: Int64) {
        self.mangaID = mangaID
        self.chapters = chapters
        self.chapterIndex = chapters.firstIndex { $0.id == startChapterID } ?? 0
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    deinit { displayLink?.invalidate() }

    override var prefersStatusBarHidden: Bool { !overlayVisible }
    override var prefersHomeIndicatorAutoHidden: Bool { !overlayVisible }
    override var preferredStatusBarStyle: UIStatusBarStyle { .lightContent }

    // MARK: Lifecycle

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        overrideUserInterfaceStyle = .dark

        collectionView = UICollectionView(frame: view.bounds, collectionViewLayout: makeLayout())
        collectionView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        collectionView.backgroundColor = .black
        collectionView.contentInsetAdjustmentBehavior = .never
        collectionView.dataSource = self
        collectionView.delegate = self
        collectionView.prefetchDataSource = self
        collectionView.isPrefetchingEnabled = true
        collectionView.showsVerticalScrollIndicator = false
        collectionView.showsHorizontalScrollIndicator = false
        collectionView.register(ReaderPageCell.self, forCellWithReuseIdentifier: ReaderPageCell.reuseID)
        collectionView.register(ReaderEndCell.self, forCellWithReuseIdentifier: ReaderEndCell.reuseID)
        view.addSubview(collectionView)

        doubleTap = UITapGestureRecognizer(target: self, action: #selector(handleDoubleTap(_:)))
        doubleTap.numberOfTapsRequired = 2
        singleTap = UITapGestureRecognizer(target: self, action: #selector(handleTap(_:)))
        singleTap.require(toFail: doubleTap)
        collectionView.addGestureRecognizer(doubleTap)
        collectionView.addGestureRecognizer(singleTap)

        buildOverlay()
        loadingSpinner.color = .white
        loadingSpinner.hidesWhenStopped = true
        view.addSubview(loadingSpinner)

        applyModeConfiguration()
        loadChapter(index: chapterIndex, restoreProgress: true)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        UIApplication.shared.isIdleTimerDisabled = true
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        UIApplication.shared.isIdleTimerDisabled = false
        stopAutoScroll()
        saveProgress()
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let safe = view.safeAreaInsets
        let w = view.bounds.width
        topBar.frame = CGRect(x: 0, y: 0, width: w, height: safe.top + 52)
        closeButton.frame = CGRect(x: 8, y: safe.top + 4, width: 44, height: 44)
        titleLabel.frame = CGRect(x: 56, y: safe.top + 4, width: w - 112, height: 44)

        let bh: CGFloat = 96 + safe.bottom
        bottomBar.frame = CGRect(x: 0, y: view.bounds.height - bh, width: w, height: bh)
        slider.frame = CGRect(x: 60, y: 12, width: w - 120, height: 30)
        pageLabel.frame = CGRect(x: 0, y: 12, width: 56, height: 30)
        previousChapterButton.frame = CGRect(x: 12, y: 50, width: 44, height: 36)
        nextChapterButton.frame = CGRect(x: w - 56, y: 50, width: 44, height: 36)
        settingsButton.frame = CGRect(x: (w - 44) / 2, y: 50, width: 44, height: 36)
        loadingSpinner.center = view.center
    }

    override func viewWillTransition(to size: CGSize, with coordinator: UIViewControllerTransitionCoordinator) {
        super.viewWillTransition(to: size, with: coordinator)
        let page = currentPage
        coordinator.animate(alongsideTransition: { _ in
            self.collectionView.collectionViewLayout.invalidateLayout()
        }, completion: { _ in
            self.scrollTo(page: page, animated: false)
        })
    }

    // MARK: Layout & modes

    private func makeLayout() -> UICollectionViewFlowLayout {
        let layout = UICollectionViewFlowLayout()
        layout.scrollDirection = mode.isPaged ? .horizontal : .vertical
        layout.minimumLineSpacing = 0
        layout.minimumInteritemSpacing = 0
        layout.sectionInset = .zero
        return layout
    }

    private func applyModeConfiguration() {
        collectionView.isPagingEnabled = mode.isPaged
        collectionView.alwaysBounceHorizontal = mode.isPaged
        collectionView.alwaysBounceVertical = !mode.isPaged
        collectionView.semanticContentAttribute = (mode == .pagedRTL) ? .forceRightToLeft : .forceLeftToRight
        doubleTap.isEnabled = mode.isPaged
        slider.transform = (mode == .pagedRTL) ? CGAffineTransform(scaleX: -1, y: 1) : .identity
        rebuildSettingsMenu()
    }

    private func setMode(_ newMode: ReaderMode) {
        guard newMode != mode else { return }
        stopAutoScroll()
        let page = currentPage
        mode = newMode
        Preferences.readerMode = newMode
        usedAspects.removeAll()
        applyModeConfiguration()
        collectionView.setCollectionViewLayout(makeLayout(), animated: false)
        collectionView.reloadData()
        collectionView.layoutIfNeeded()
        scrollTo(page: page, animated: false)
    }

    private func targetWidthPx() -> Int {
        let factor: CGFloat = mode.isPaged ? 1.6 : 1.0   // headroom for zooming
        return Int(collectionView.bounds.width * UIScreen.main.scale * factor)
    }

    private func request(for index: Int) -> ImagePipeline.Request {
        ImagePipeline.Request(url: pages[index].imageUrl, referer: referer, widthPx: targetWidthPx(), cornerPx: 0)
    }

    private func aspect(for index: Int) -> CGFloat {
        if let a = imagePipeline.cachedAspect(url: pages[index].imageUrl) { return a }
        return usedAspects[index] ?? 1.45
    }

    // MARK: Chapter loading

    private var chapter: StoredChapter { chapters[chapterIndex] }
    private var nextChapterIndex: Int? { chapterIndex > 0 ? chapterIndex - 1 : nil }          // newest-first list
    private var previousChapterIndex: Int? { chapterIndex + 1 < chapters.count ? chapterIndex + 1 : nil }

    private func loadChapter(index: Int, restoreProgress: Bool) {
        chapterIndex = index
        loadedChapterToken += 1
        let token = loadedChapterToken
        stopAutoScroll()
        pages = []
        usedAspects.removeAll()
        probing.removeAll()
        prefetchedUpTo = -1
        currentPage = 0
        collectionView.reloadData()
        titleLabel.text = chapter.name
        updateOverlay()
        loadingSpinner.startAnimating()

        let ch = chapter
        Task { @MainActor [self] in
            do {
                let list = try await core.chapterPages(chapterId: ch.id)
                guard token == loadedChapterToken else { return }
                loadingSpinner.stopAnimating()
                guard !list.pages.isEmpty else { throw VelvetError.NotFound(message: "This chapter has no pages.") }
                pages = list.pages
                referer = list.referer
                collectionView.reloadData()
                collectionView.layoutIfNeeded()
                let start = (restoreProgress && !ch.read) ? min(Int(ch.lastPageRead), pages.count - 1) : 0
                scrollTo(page: start, animated: false)
                pageChanged(to: start)
            } catch {
                guard token == loadedChapterToken else { return }
                loadingSpinner.stopAnimating()
                let alert = UIAlertController(title: "Could not load chapter", message: error.localizedDescriptionForUser, preferredStyle: .alert)
                alert.addAction(UIAlertAction(title: "Retry", style: .default) { [weak self] _ in
                    self?.loadChapter(index: index, restoreProgress: restoreProgress)
                })
                alert.addAction(UIAlertAction(title: "Close", style: .cancel) { [weak self] _ in self?.close() })
                present(alert, animated: true)
            }
        }
    }

    private func open(chapterAt index: Int?) {
        guard let index else { return }
        saveProgress()
        loadChapter(index: index, restoreProgress: false)
    }

    // MARK: Navigation within a chapter

    private var itemCount: Int { pages.isEmpty ? 0 : pages.count + 1 }   // + end cell

    private func scrollTo(page: Int, animated: Bool) {
        guard itemCount > 0 else { return }
        let item = max(0, min(page, itemCount - 1))
        let position: UICollectionView.ScrollPosition = mode.isPaged ? .centeredHorizontally : .top
        collectionView.scrollToItem(at: IndexPath(item: item, section: 0), at: position, animated: animated)
    }

    private func step(_ delta: Int) {
        let target = max(0, min(currentPageIncludingEnd() + delta, itemCount - 1))
        scrollTo(page: target, animated: true)
    }

    private func currentPageIncludingEnd() -> Int {
        let center = CGPoint(x: collectionView.contentOffset.x + collectionView.bounds.midX,
                             y: collectionView.contentOffset.y + collectionView.bounds.midY)
        if let ip = collectionView.indexPathForItem(at: center) { return ip.item }
        return currentPage
    }

    private func pageChanged(to item: Int) {
        guard !pages.isEmpty else { return }
        let page = min(item, pages.count - 1)
        let changed = page != currentPage
        currentPage = page
        updateOverlay()
        if changed || prefetchedUpTo < 0 { prefetchAhead(from: page) }
        if mode == .webtoon { probeAspects(from: page) }
        if item >= pages.count { saveProgress(forceRead: true) }
    }

    private func prefetchAhead(from page: Int) {
        let upper = min(pages.count - 1, page + 8)
        guard upper > prefetchedUpTo else { return }
        let urls = ((max(page, prefetchedUpTo + 1))...upper).map { pages[$0].imageUrl }
        prefetchedUpTo = upper
        let ref = referer
        Task.detached(priority: .utility) { await core.prefetchImages(urls: urls, referer: ref) }
    }

    private func probeAspects(from page: Int) {
        let upper = min(pages.count - 1, page + 10)
        guard page <= upper else { return }
        for index in page...upper where !probing.contains(index) && imagePipeline.cachedAspect(url: pages[index].imageUrl) == nil {
            probing.insert(index)
            let (url, ref, token) = (pages[index].imageUrl, referer, loadedChapterToken)
            Task { [weak self] in
                guard let a = await imagePipeline.probeAspect(url: url, referer: ref) else { return }
                await MainActor.run {
                    guard let self, token == self.loadedChapterToken else { return }
                    self.aspectKnown(index: index, aspect: a)
                }
            }
        }
    }

    /// Called when the true aspect ratio of a webtoon page becomes known.
    private func aspectKnown(index: Int, aspect: CGFloat) {
        guard mode == .webtoon, index < pages.count else { return }
        let width = collectionView.bounds.width
        guard let used = usedAspects[index], abs(used - aspect) > 0.002 else { return }
        let delta = width * (aspect - used)
        let firstVisible = collectionView.indexPathsForVisibleItems.map { $0.item }.min() ?? 0
        UIView.performWithoutAnimation {
            collectionView.collectionViewLayout.invalidateLayout()
            collectionView.layoutIfNeeded()
            // Keep what the user is looking at in place when a page above changes height.
            if index < firstVisible && !isAutoScrolling {
                collectionView.contentOffset.y += delta
            }
        }
    }

    // MARK: Progress

    private func saveProgress(forceRead: Bool = false) {
        guard !pages.isEmpty else { return }
        let finished = forceRead || currentPage >= pages.count - 1 && currentPageIncludingEnd() >= pages.count - 1
        try? core.setChapterProgress(chapterId: chapter.id, lastPage: UInt32(currentPage), read: finished)
    }

    // MARK: Gestures

    @objc private func handleTap(_ g: UITapGestureRecognizer) {
        let p = g.location(in: view)
        if mode.isPaged {
            let x = p.x / view.bounds.width
            if x < 0.28 { step(mode == .pagedRTL ? 1 : -1) }
            else if x > 0.72 { step(mode == .pagedRTL ? -1 : 1) }
            else { setOverlay(visible: !overlayVisible) }
        } else {
            let y = p.y / view.bounds.height
            if overlayVisible || (y >= 0.25 && y <= 0.75) {
                setOverlay(visible: !overlayVisible)
            } else {
                stopAutoScroll()
                let delta = view.bounds.height * 0.85 * (y < 0.25 ? -1 : 1)
                let maxY = max(0, collectionView.contentSize.height - collectionView.bounds.height)
                let target = min(max(0, collectionView.contentOffset.y + delta), maxY)
                collectionView.setContentOffset(CGPoint(x: 0, y: target), animated: true)
            }
        }
    }

    @objc private func handleDoubleTap(_ g: UITapGestureRecognizer) {
        let p = g.location(in: collectionView)
        guard let ip = collectionView.indexPathForItem(at: p),
              let cell = collectionView.cellForItem(at: ip) as? ReaderPageCell else { return }
        cell.toggleZoom(at: g.location(in: cell))
    }

    // MARK: Overlay

    private func buildOverlay() {
        topBar.alpha = 0
        bottomBar.alpha = 0
        topBar.isUserInteractionEnabled = false
        bottomBar.isUserInteractionEnabled = false

        closeButton.setImage(UIImage(systemName: "chevron.down"), for: .normal)
        closeButton.tintColor = .white
        closeButton.addTarget(self, action: #selector(closeTapped), for: .touchUpInside)
        titleLabel.textColor = .white
        titleLabel.font = .systemFont(ofSize: 16, weight: .semibold)
        titleLabel.textAlignment = .center
        topBar.contentView.addSubview(closeButton)
        topBar.contentView.addSubview(titleLabel)

        pageLabel.textColor = .white
        pageLabel.font = .monospacedDigitSystemFont(ofSize: 13, weight: .medium)
        pageLabel.textAlignment = .center
        slider.tintColor = Theme.accent
        slider.addTarget(self, action: #selector(sliderChanged), for: .valueChanged)

        previousChapterButton.setImage(UIImage(systemName: "backward.end"), for: .normal)
        nextChapterButton.setImage(UIImage(systemName: "forward.end"), for: .normal)
        settingsButton.setImage(UIImage(systemName: "slider.horizontal.3"), for: .normal)
        [previousChapterButton, nextChapterButton, settingsButton].forEach { $0.tintColor = .white }
        previousChapterButton.addTarget(self, action: #selector(previousChapterTapped), for: .touchUpInside)
        nextChapterButton.addTarget(self, action: #selector(nextChapterTapped), for: .touchUpInside)
        settingsButton.showsMenuAsPrimaryAction = true

        [pageLabel, slider, previousChapterButton, nextChapterButton, settingsButton].forEach { bottomBar.contentView.addSubview($0) }
        view.addSubview(topBar)
        view.addSubview(bottomBar)
    }

    private func rebuildSettingsMenu() {
        let modes = ReaderMode.allCases.map { m in
            UIAction(title: m.title, state: m == mode ? .on : .off) { [weak self] _ in
                self?.setMode(m)
            }
        }
        var children: [UIMenuElement] = [UIMenu(title: "Reading mode", options: .displayInline, children: modes)]
        if mode == .webtoon {
            let toggle = UIAction(title: isAutoScrolling ? "Stop auto-scroll" : "Start auto-scroll",
                                  image: UIImage(systemName: isAutoScrolling ? "pause" : "play")) { [weak self] _ in
                guard let self else { return }
                self.isAutoScrolling ? self.stopAutoScroll() : self.startAutoScroll()
                self.setOverlay(visible: false)
            }
            let speeds: [(String, Double)] = [("Slow", 60), ("Normal", 120), ("Fast", 240), ("Very fast", 420)]
            let speedMenu = UIMenu(title: "Auto-scroll speed", options: .displayInline, children: speeds.map { s in
                UIAction(title: s.0, state: Preferences.autoScrollSpeed == s.1 ? .on : .off) { [weak self] _ in
                    Preferences.autoScrollSpeed = s.1
                    self?.rebuildSettingsMenu()
                }
            })
            children += [toggle, speedMenu]
        }
        settingsButton.menu = UIMenu(children: children)
    }

    private func setOverlay(visible: Bool) {
        overlayVisible = visible
        topBar.isUserInteractionEnabled = visible
        bottomBar.isUserInteractionEnabled = visible
        UIView.animate(withDuration: 0.2) {
            self.topBar.alpha = visible ? 1 : 0
            self.bottomBar.alpha = visible ? 1 : 0
            self.setNeedsStatusBarAppearanceUpdate()
            self.setNeedsUpdateOfHomeIndicatorAutoHidden()
        }
    }

    private func updateOverlay() {
        let total = max(pages.count, 1)
        slider.minimumValue = 1
        slider.maximumValue = Float(max(total, 2))
        slider.isEnabled = total > 1
        if !slider.isTracking { slider.value = Float(currentPage + 1) }
        pageLabel.text = pages.isEmpty ? "–" : "\(currentPage + 1)/\(pages.count)"
        // The list is newest-first: "next" is the lower index.
        nextChapterButton.isEnabled = nextChapterIndex != nil
        previousChapterButton.isEnabled = previousChapterIndex != nil
        // In RTL the visual left/right meaning of the buttons is mirrored.
        titleLabel.text = chapter.name
    }

    @objc private func sliderChanged() {
        let page = Int(slider.value.rounded()) - 1
        scrollTo(page: page, animated: false)
        pageChanged(to: page)
    }

    @objc private func nextChapterTapped() { open(chapterAt: nextChapterIndex) }
    @objc private func previousChapterTapped() { open(chapterAt: previousChapterIndex) }
    @objc private func closeTapped() { close() }

    private func close() {
        saveProgress()
        dismiss(animated: true)
    }

    // MARK: Auto-scroll (webtoon)

    private func startAutoScroll() {
        guard mode == .webtoon, displayLink == nil else { return }
        autoScrollY = collectionView.contentOffset.y
        let link = CADisplayLink(target: self, selector: #selector(autoScrollTick(_:)))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
        link.add(to: .main, forMode: .common)
        displayLink = link
        rebuildSettingsMenu()
    }

    private func stopAutoScroll() {
        guard displayLink != nil else { return }
        displayLink?.invalidate()
        displayLink = nil
        rebuildSettingsMenu()
    }

    @objc private func autoScrollTick(_ link: CADisplayLink) {
        // Use the frame's real duration so speed is independent of 60 / 120 Hz.
        let dt = link.targetTimestamp - link.timestamp
        autoScrollY += CGFloat(Preferences.autoScrollSpeed * dt)
        let maxY = max(0, collectionView.contentSize.height - collectionView.bounds.height)
        if autoScrollY >= maxY {
            autoScrollY = maxY
            stopAutoScroll()
        }
        collectionView.contentOffset.y = autoScrollY
        pageChanged(to: currentPageIncludingEnd())
    }
}

// MARK: - Data source, delegate, prefetching

extension ReaderViewController: UICollectionViewDataSource, UICollectionViewDelegateFlowLayout, UICollectionViewDataSourcePrefetching {
    func collectionView(_ collectionView: UICollectionView, numberOfItemsInSection section: Int) -> Int { itemCount }

    func collectionView(_ collectionView: UICollectionView, cellForItemAt indexPath: IndexPath) -> UICollectionViewCell {
        if indexPath.item >= pages.count {
            let cell = collectionView.dequeueReusableCell(withReuseIdentifier: ReaderEndCell.reuseID, for: indexPath) as! ReaderEndCell
            let nextName = nextChapterIndex.map { chapters[$0].name }
            let prevName = previousChapterIndex.map { chapters[$0].name }
            cell.configure(finished: chapter.name, next: nextName, previous: prevName)
            cell.onNext = { [weak self] in self?.open(chapterAt: self?.nextChapterIndex) }
            cell.onPrevious = { [weak self] in self?.open(chapterAt: self?.previousChapterIndex) }
            return cell
        }
        let cell = collectionView.dequeueReusableCell(withReuseIdentifier: ReaderPageCell.reuseID, for: indexPath) as! ReaderPageCell
        let index = indexPath.item
        let token = loadedChapterToken
        cell.configure(request: request(for: index), zoomable: mode.isPaged) { [weak self] aspect in
            guard let self, token == self.loadedChapterToken else { return }
            self.aspectKnown(index: index, aspect: aspect)
        }
        return cell
    }

    func collectionView(_ collectionView: UICollectionView, layout collectionViewLayout: UICollectionViewLayout,
                        sizeForItemAt indexPath: IndexPath) -> CGSize {
        let bounds = collectionView.bounds.size
        if mode.isPaged { return bounds }
        if indexPath.item >= pages.count { return CGSize(width: bounds.width, height: max(bounds.height * 0.7, 360)) }
        let a = aspect(for: indexPath.item)
        usedAspects[indexPath.item] = a
        return CGSize(width: bounds.width, height: (bounds.width * a).rounded())
    }

    func collectionView(_ collectionView: UICollectionView, prefetchItemsAt indexPaths: [IndexPath]) {
        for ip in indexPaths where ip.item < pages.count { imagePipeline.preload(request(for: ip.item)) }
    }

    // Scroll tracking

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        guard scrollView === collectionView, !pages.isEmpty, !isAutoScrolling else { return }
        if scrollView.isDragging || scrollView.isDecelerating { pageChanged(to: currentPageIncludingEnd()) }
    }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
        if scrollView === collectionView { stopAutoScroll() }
    }

    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) {
        guard scrollView === collectionView else { return }
        pageChanged(to: currentPageIncludingEnd())
        saveProgress()
    }

    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
        guard scrollView === collectionView, !decelerate else { return }
        pageChanged(to: currentPageIncludingEnd())
        saveProgress()
    }

    func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) {
        guard scrollView === collectionView else { return }
        pageChanged(to: currentPageIncludingEnd())
        saveProgress()
    }
}

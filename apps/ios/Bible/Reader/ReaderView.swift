import UIKit

@MainActor
protocol ReaderViewDelegate: AnyObject {
    /// The verse at the reading line changed.
    func reader(_ reader: ReaderView, didReach chapter: Int, verse: Int)
    func reader(_ reader: ReaderView, didTapVerse verse: Int, inChapter chapter: Int)
    func reader(_ reader: ReaderView, didTapNoteOf verse: Int, inChapter chapter: Int)
    /// A tap away from any verse.
    func readerDidTapPage(_ reader: ReaderView)
    /// The reader is scrolling on through the text (`true`) or back.
    func reader(_ reader: ReaderView, isReadingOn: Bool)
    func reader(_ reader: ReaderView, booksPan state: UIGestureRecognizer.State, translation: CGFloat, velocity: CGFloat)
    /// A passage being recalled was revealed further.
    func reader(_ reader: ReaderView, recallChanged status: RecallStatus)
    /// An online chapter is still loading and the reader wants a refresh once the core updates.
    func reader(_ reader: ReaderView, needsOnlineUpdateSince version: UInt64)
    /// The status of the chapter at the reading line changed (loading, offline, error, ready).
    func reader(_ reader: ReaderView, didChangeChapterStatus status: ChapterStatus)
}

/// A verse picked in the reader, by chapter index (0 = Genesis 1) and verse number.
struct SelectedVerse: Hashable, Comparable {
    var chapter: Int
    var verse: Int

    static func < (a: SelectedVerse, b: SelectedVerse) -> Bool {
        (a.chapter, a.verse) < (b.chapter, b.verse)
    }
}

/// Verses picked in one book, in any of its chapters.
struct VerseSelection: Equatable {
    var book: UInt8
    var verses: Set<SelectedVerse>

    func verses(in chapter: Int) -> Set<Int> {
        Set(verses.filter { $0.chapter == chapter }.map(\.verse))
    }

    var chapters: [Int] { Set(verses.map(\.chapter)).sorted() }
}

/// Where the reader gets a chapter's text (in the current translation and options) and its
/// highlights, notes and bookmarks. Called off the main thread too.
struct ChapterSource: Sendable {
    let content: @Sendable (Int) -> ChapterContent
    let marks: @Sendable (Int) -> [VerseMarks]
    let isOnline: Bool
    let notice: String?
    let onlineVersion: @Sendable () -> UInt64

    func marksByVerse(_ index: Int) -> [Int: VerseMarks] {
        Dictionary(marks(index).map { (Int($0.verse), $0) }, uniquingKeysWith: { a, _ in a })
    }

    static func typeset(_ source: ChapterSource?, _ index: Int, _ style: Typography) -> ChapterLayout {
        let content = source?.content(index) ?? ChapterContent(
            index: UInt16(index), book: 0, chapter: 1, status: .missing, bookName: "", bookTitle: "", blocks: [])
        let layout = ChapterLayout(content: content, typography: style, notice: source?.notice)
        layout.marks = source?.marksByVerse(index) ?? [:]
        return layout
    }
}

/// The reader: the whole Bible as one continuous scroll. It keeps a window of typeset chapters
/// around what's on screen, adding chapters as they come near and dropping those far away, and
/// moves the content (with the offset) when it adds or drops above, so scrolling never ends
/// until Genesis 1 or Revelation 22. Text is drawn into fixed-height tiles, so only what's on
/// screen is ever drawn.
final class ReaderView: UIScrollView, UIScrollViewDelegate {
    weak var readerDelegate: ReaderViewDelegate?

    var source: ChapterSource?

    /// Distance from the top of the view to the line the reading position is read at (just
    /// under the toolbar).
    var readingLine: CGFloat = 100 {
        didSet {
            guard readingLine != oldValue else { return }
            // Rotation changes the toolbar's safe area. Keep the same content at the
            // reading line before the new width is typeset, including at chapter boundaries.
            let offset = contentOffset.y + oldValue - readingLine
            contentInset.top = readingLine
            contentOffset.y = offset
        }
    }

    var selection: VerseSelection? {
        didSet {
            if selection != oldValue { redrawTiles() }
        }
    }

    private(set) var theme = Theme.light
    private var style: Typography?
    private var sourceKey: AnyHashable?

    private struct Placed {
        let layout: ChapterLayout
        var y: CGFloat
        var maxY: CGFloat { y + layout.height }
    }

    private var placed: [Placed] = []
    private var pendingJump: (chapter: Int, verse: Int, animated: Bool, flash: Bool)?
    /// A verse jump waiting on an online chapter that was still loading when requested.
    private var pendingJumpTarget: (chapter: Int, verse: Int, flash: Bool)?
    /// The core's online update version captured right before a `.pending` chapter was requested.
    private var pendingOnlineSince: UInt64?
    private var reported: (chapter: Int, verse: Int)?
    private var reportedStatus: ChapterStatus?
    private var lastOffset: CGFloat = 0
    private var travel: CGFloat = 0
    private var accessibilityCache: [UIAccessibilityElement]?
    private lazy var tapGate = TapGate(reader: self)

    /// A memorised passage being recalled in place, and one waiting for its chapter to be placed.
    private(set) var recall: RecallSession?
    private var recallRequest: (passage: MemorisedPassage, letters: Bool, whole: Bool)?
    /// Which showing of a passage the recall is (`RecallRun.id`).
    private var recallID: UUID?
    private var recallStatus: RecallStatus?
    private var recallLink: CADisplayLink?
    private lazy var recallGate = RecallGate(reader: self)
    private lazy var recallPan: UIPanGestureRecognizer = {
        let pan = UIPanGestureRecognizer(target: self, action: #selector(recallPanned(_:)))
        pan.delegate = recallGate
        pan.isEnabled = false
        return pan
    }()
    private let recallTicks = UISelectionFeedbackGenerator()
    var booksGestureEnabled = true
    private lazy var booksGate = BooksGate(reader: self)
    private lazy var booksPan: UIPanGestureRecognizer = {
        let pan = UIPanGestureRecognizer(target: self, action: #selector(booksPanned(_:)))
        pan.delegate = booksGate
        return pan
    }()

    private let tileHeight: CGFloat = 256
    private var tileOrigin: CGFloat = 0
    private var tiles: [Int: Tile] = [:]
    private var spareTiles: [Tile] = []

    /// Typesetting a chapter takes a few milliseconds, enough to drop a frame mid-fling, so the
    /// chapter beyond each end of the window is typeset here before it's needed.
    private let typesetQueue = DispatchQueue(label: "dev.bible-rs.ios.typeset", qos: .userInitiated)
    private var ahead: [Int: ChapterLayout] = [:]
    /// Chapters of a passage being recalled that aren't placed yet.
    private var recallAhead: [Int: ChapterLayout] = [:]
    private var queued: Set<Int> = []
    /// Bumped when text, type or marks change, so work queued before is thrown away.
    private var generation = 0

    static let chapterCount = 1189

    override init(frame: CGRect) {
        super.init(frame: frame)
        delegate = self
        contentInsetAdjustmentBehavior = .never
        showsVerticalScrollIndicator = false
        showsHorizontalScrollIndicator = false
        alwaysBounceVertical = true
        scrollsToTop = true
        decelerationRate = .normal
        contentInset = UIEdgeInsets(top: readingLine, left: 0, bottom: 0, right: 0)
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        tap.delegate = tapGate
        addGestureRecognizer(tap)
        addGestureRecognizer(booksPan)
        addGestureRecognizer(recallPan)
        isAccessibilityElement = false
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    // MARK: Configuration

    /// Sets the type and the text source (`key` changes with the translation or content
    /// options). Changing either typesets everything again, keeping the reading position.
    func configure(style: Typography, theme: Theme, key: AnyHashable) {
        let themeChanged = theme != self.theme
        self.theme = theme
        backgroundColor = theme.paper
        if style != self.style || key != sourceKey {
            self.style = style
            sourceKey = key
            discardAhead()
            relayout()
        } else if themeChanged {
            for tile in tiles.values { tile.backgroundColor = theme.paper }
            redrawTiles()
        }
    }

    func jump(to chapter: Int, verse: Int, animated: Bool, flash: Bool) {
        pendingJump = (chapter, verse, animated, flash)
        setNeedsLayout()
    }

    /// Reads highlights, notes and bookmarks again and redraws.
    func reloadMarks() {
        discardAhead()
        for p in placed { p.layout.marks = source?.marksByVerse(p.layout.index) ?? [:] }
        accessibilityCache = nil
        redrawTiles()
    }

    /// Re-reads any placed chapters whose online fetch was pending, failed, or waiting for a key.
    func refreshOnlineChapters() {
        guard let style = effectiveStyle, !placed.isEmpty else { return }
        discardAhead()
        var changed = false
        var readingY = contentOffset.y + readingLine
        for i in placed.indices {
            let old = placed[i]
            let status = old.layout.content.status
            guard status != .ready && status != .missing else { continue }
            let fresh = typeset(old.layout.index, style)
            guard fresh.content.status != status || fresh.height != old.layout.height else { continue }
            let dy = fresh.height - old.layout.height
            let wasAboveReadingLine = old.maxY <= readingY
            placed[i] = Placed(layout: fresh, y: old.y)
            for j in (i + 1)..<placed.count {
                placed[j].y += dy
            }
            if wasAboveReadingLine {
                let offset = contentOffset.y + dy
                lastOffset += dy
                readingY += dy
                for layer in flashLayers { layer.position.y += dy }
                if dy > 0 {
                    contentSize.height = placed.last?.maxY ?? 0
                    contentOffset.y = offset
                } else {
                    contentOffset.y = offset
                    contentSize.height = placed.last?.maxY ?? 0
                }
            } else {
                contentSize.height = placed.last?.maxY ?? 0
                if fresh.content.status == .ready, let target = pendingJumpTarget, target.chapter == fresh.index {
                    pendingJumpTarget = nil
                    contentOffset = CGPoint(x: 0, y: offset(for: placed[i], verse: target.verse))
                    if target.flash { flash(chapter: fresh.index, verse: target.verse) }
                }
            }
            changed = true
        }
        if changed {
            for tile in tiles.values { recycle(tile) }
            tiles.removeAll()
            tileOrigin = 0
            accessibilityCache = nil
            UIAccessibility.post(notification: .layoutChanged, argument: nil)
            fill(style)
            bindRecall()
            updateTiles()
            report()
        }
        notifyIfPending()
    }

    // MARK: Layout

    private var effectiveStyle: Typography? {
        guard var s = style, bounds.width > 0 else { return nil }
        s.width = bounds.width
        s.safeLeft = safeAreaInsets.left
        s.safeRight = safeAreaInsets.right
        return s
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard let style = effectiveStyle else { return }
        if let first = placed.first, first.layout.typography != style {
            relayout()
            return
        }
        if let jump = pendingJump {
            pendingJump = nil
            perform(jump, style: style)
        }
        if placed.isEmpty { return }
        fill(style)
        bindRecall()
        updateTiles()
        report()
        typesetAhead(style)
        notifyIfPending()
    }

    override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        setNeedsLayout()
    }

    private func perform(_ jump: (chapter: Int, verse: Int, animated: Bool, flash: Bool), style: Typography) {
        let chapter = min(max(jump.chapter, 0), Self.chapterCount - 1)
        if jump.animated, let p = placed.first(where: { $0.layout.index == chapter }) {
            let target = offset(for: p, verse: jump.verse)
            if abs(target - contentOffset.y) < bounds.height * 3 {
                setContentOffset(CGPoint(x: 0, y: target), animated: true)
                if jump.flash { flash(chapter: chapter, verse: jump.verse) }
                return
            }
        }
        reset(around: chapter, style: style)
        guard let p = placed.first else { return }
        contentOffset = CGPoint(x: 0, y: offset(for: p, verse: jump.verse))
        if p.layout.content.status == .pending, jump.verse > 1 || jump.flash {
            pendingJumpTarget = (chapter, jump.verse, jump.flash)
        } else {
            pendingJumpTarget = nil
        }
        fill(style)
        if jump.flash, p.layout.content.status == .ready { flash(chapter: chapter, verse: jump.verse) }
    }

    /// The offset that puts a verse (or the chapter's head, for verse 1) at the reading line.
    private func offset(for p: Placed, verse: Int) -> CGFloat {
        if verse > 1, let top = p.layout.top(of: verse) {
            return p.y + top - readingLine - p.layout.typography.s(12)
        }
        return p.y - readingLine
    }

    /// Typesets again (new type, translation or width), keeping the verse at the reading line
    /// where it was.
    private func relayout() {
        guard let style = effectiveStyle, !placed.isEmpty, let anchor = readingPosition() else { return }
        reset(around: anchor.chapter, style: style)
        guard let p = placed.first else { return }
        if p.layout.content.status == .pending, anchor.verse > 1 {
            pendingJumpTarget = (anchor.chapter, anchor.verse, false)
        } else {
            pendingJumpTarget = nil
        }
        let top = p.layout.top(of: anchor.verse) ?? 0
        // A shorter heading must not move a chapter-start anchor into the previous chapter.
        let local = max(0, top + anchor.lines * style.lineHeight)
        contentOffset = CGPoint(x: 0, y: p.y + local - readingLine)
        fill(style)
        // Before the new tiles draw, or they'd show the passage from the old layout's recall.
        bindRecall()
        updateTiles()
        report()
        notifyIfPending()
    }

    private func reset(around chapter: Int, style: Typography) {
        for tile in tiles.values { recycle(tile) }
        tiles.removeAll()
        pendingOnlineSince = nil
        placed = [Placed(layout: typeset(chapter, style), y: 0)]
        tileOrigin = 0
        contentSize = CGSize(width: bounds.width, height: placed[0].maxY)
        accessibilityCache = nil
        reported = nil
        reportedStatus = nil
    }

    private func typeset(_ index: Int, _ style: Typography) -> ChapterLayout {
        // Typeset for the recall before it was placed, so the recall stays bound to it.
        if let layout = recallAhead.removeValue(forKey: index), layout.typography == style { return layout }
        if let layout = ahead.removeValue(forKey: index), layout.typography == style { return layout }
        let versionBefore = source?.onlineVersion() ?? 0
        let layout = ChapterSource.typeset(source, index, style)
        if layout.content.status == .pending {
            pendingOnlineSince = pendingOnlineSince.map { min($0, versionBefore) } ?? versionBefore
        }
        return layout
    }

    private func notifyIfPending() {
        let hasPending = placed.contains(where: { $0.layout.content.status == .pending })
            || recallAhead.values.contains(where: { $0.content.status == .pending })
        guard hasPending else {
            pendingOnlineSince = nil
            return
        }
        let since = pendingOnlineSince ?? source?.onlineVersion() ?? 0
        pendingOnlineSince = nil
        readerDelegate?.reader(self, needsOnlineUpdateSince: since)
    }

    /// Queues the chapters just past each end of the window.
    private func typesetAhead(_ style: Typography) {
        guard source?.isOnline != true else { return }
        guard let first = placed.first?.layout.index, let last = placed.last?.layout.index else { return }
        let wanted = [last + 1, first - 1].filter { (0..<Self.chapterCount).contains($0) }
        ahead = ahead.filter { wanted.contains($0.key) }
        for index in wanted where ahead[index] == nil && !queued.contains(index) {
            queued.insert(index)
            let (source, generation) = (source, generation)
            typesetQueue.async { [weak self] in
                let layout = ChapterSource.typeset(source, index, style)
                DispatchQueue.main.async {
                    guard let self, generation == self.generation else { return }
                    self.queued.remove(index)
                    self.ahead[index] = layout
                }
            }
        }
    }

    private func discardAhead() {
        generation += 1
        ahead.removeAll()
        recallAhead.removeAll()
        queued.removeAll()
    }

    private func canExpandPast(_ layout: ChapterLayout) -> Bool {
        switch layout.content.status {
        case .ready, .missing: true
        case .pending, .noKey, .failed: false
        }
    }

    /// Adds chapters within a screen and a half of the visible area and drops those beyond four.
    private func fill(_ style: Typography) {
        let height = max(bounds.height, 1)
        let ahead = height * (source?.isOnline == true ? 0.5 : 1.5)
        let keep = height * 4
        var changed = false

        while let last = placed.last, canExpandPast(last.layout), last.maxY < contentOffset.y + height + ahead,
            last.layout.index + 1 < Self.chapterCount
        {
            placed.append(Placed(layout: typeset(last.layout.index + 1, style), y: last.maxY))
            changed = true
        }
        while let first = placed.first, canExpandPast(first.layout), first.y > contentOffset.y - ahead,
            first.layout.index > 0
        {
            let layout = typeset(first.layout.index - 1, style)
            shift(by: layout.height)
            placed.insert(Placed(layout: layout, y: 0), at: 0)
            changed = true
        }
        while placed.count > 1, let last = placed.last, last.y > contentOffset.y + height + keep {
            placed.removeLast()
            changed = true
        }
        while placed.count > 1, placed[0].maxY < contentOffset.y - keep {
            let h = placed[0].layout.height
            placed.removeFirst()
            shift(by: -h)
            changed = true
        }
        if changed {
            contentSize = CGSize(width: bounds.width, height: placed.last?.maxY ?? 0)
            accessibilityCache = nil
            UIAccessibility.post(notification: .layoutChanged, argument: nil)
        }
    }

    /// Moves everything down by `dy` (up if negative) without anything moving on screen.
    private func shift(by dy: CGFloat) {
        for i in placed.indices { placed[i].y += dy }
        tileOrigin += dy
        for tile in tiles.values { tile.frame.origin.y += dy }
        for layer in flashLayers { layer.position.y += dy }
        // The offset must stay inside the content throughout, or the scroll view clamps it.
        let offset = contentOffset.y + dy
        lastOffset += dy
        if dy > 0 {
            contentSize.height += dy
            contentOffset.y = offset
        } else {
            contentOffset.y = offset
            contentSize.height += dy
        }
    }

    // MARK: Tiles

    fileprivate final class Tile: UIView {
        weak var reader: ReaderView?

        override func draw(_ rect: CGRect) {
            reader?.drawTile(self, rect)
        }
    }

    private func updateTiles() {
        guard bounds.height > 0 else { return }
        let top = contentOffset.y - tileHeight
        let bottom = contentOffset.y + bounds.height + tileHeight
        let first = Int(((top - tileOrigin) / tileHeight).rounded(.down))
        let last = Int(((bottom - tileOrigin) / tileHeight).rounded(.down))
        let contentBottom = contentSize.height
        for (k, tile) in tiles where k < first || k > last {
            recycle(tile)
            tiles[k] = nil
        }
        for k in first...max(first, last) where tiles[k] == nil {
            let y = tileOrigin + CGFloat(k) * tileHeight
            guard y + tileHeight > 0, y < contentBottom else { continue }
            let tile = spareTiles.popLast() ?? makeTile()
            tile.frame = CGRect(x: 0, y: y, width: bounds.width, height: tileHeight)
            tile.backgroundColor = theme.paper
            tile.setNeedsDisplay()
            insertSubview(tile, at: 0)
            tiles[k] = tile
        }
    }

    private func makeTile() -> Tile {
        let tile = Tile()
        tile.reader = self
        tile.isOpaque = true
        tile.contentMode = .redraw
        tile.isUserInteractionEnabled = false
        return tile
    }

    private func recycle(_ tile: Tile) {
        tile.removeFromSuperview()
        if spareTiles.count < 6 { spareTiles.append(tile) }
    }

    private func redrawTiles() {
        for tile in tiles.values { tile.setNeedsDisplay() }
    }

    fileprivate func drawTile(_ tile: Tile, _ rect: CGRect) {
        guard let ctx = UIGraphicsGetCurrentContext() else { return }
        let area = rect.offsetBy(dx: 0, dy: tile.frame.minY)
        for p in placed where p.maxY > area.minY && p.y < area.maxY {
            ctx.saveGState()
            ctx.translateBy(x: 0, y: p.y - tile.frame.minY)
            let selected = selection?.verses(in: p.layout.index) ?? []
            var decorations = ChapterLayout.Decorations(theme: theme, selected: selected)
            if let recall, recall.isBound(to: p.layout) {
                decorations.recall = recall
            } else if recall != nil || recallRequest != nil {
                decorations.dimmed = true
            }
            p.layout.draw(area.offsetBy(dx: 0, dy: -p.y), decorations: decorations)
            ctx.restoreGState()
        }
        LaunchClock.mark("First page drawn")
    }

    // MARK: Flash

    private var flashLayers: [CALayer] = []

    /// Briefly marks a verse arrived at from search or a reference.
    func flash(chapter: Int, verse: Int) {
        guard verse > 0, let p = placed.first(where: { $0.layout.index == chapter }) else { return }
        let bands = p.layout.bands(of: verse)
        guard !bands.isEmpty else { return }
        let path = UIBezierPath()
        for band in bands {
            path.append(UIBezierPath(roundedRect: band.offsetBy(dx: 0, dy: p.y), cornerRadius: p.layout.typography.s(4)))
        }
        let layer = CAShapeLayer()
        layer.frame = CGRect(x: 0, y: 0, width: bounds.width, height: 1)
        layer.path = path.cgPath
        layer.fillColor = theme.accent.withAlphaComponent(theme.isDark ? 0.28 : 0.16).cgColor
        layer.opacity = 0
        self.layer.addSublayer(layer)
        flashLayers.append(layer)
        let fade = CAKeyframeAnimation(keyPath: "opacity")
        fade.values = [0, 1, 1, 0]
        fade.keyTimes = [0, 0.12, 0.55, 1]
        fade.duration = 1.8
        CATransaction.begin()
        CATransaction.setCompletionBlock { [weak self, weak layer] in
            layer?.removeFromSuperlayer()
            self?.flashLayers.removeAll { $0 === layer }
        }
        layer.add(fade, forKey: "flash")
        CATransaction.commit()
    }

    // MARK: Position

    /// The chapter and verse at the reading line, and how many lines below the verse's top the
    /// line is (negative in the chapter's head).
    private func readingPosition() -> (chapter: Int, verse: Int, lines: CGFloat)? {
        let line = contentOffset.y + readingLine
        guard let p = placed.first(where: { line < $0.maxY }) ?? placed.last else { return nil }
        let local = line - p.y
        let verse = p.layout.verse(atY: local + p.layout.typography.s(12))
        let top = p.layout.top(of: verse) ?? 0
        return (p.layout.index, verse, (local - top) / p.layout.typography.lineHeight)
    }

    private func report() {
        guard let position = readingPosition() else { return }
        if reported?.chapter != position.chapter || reported?.verse != position.verse {
            reported = (position.chapter, position.verse)
            readerDelegate?.reader(self, didReach: position.chapter, verse: position.verse)
        }
        if let p = placed.first(where: { $0.layout.index == position.chapter }) {
            let status = p.layout.content.status
            if reportedStatus != status {
                reportedStatus = status
                readerDelegate?.reader(self, didChangeChapterStatus: status)
            }
        }
    }

    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
        pendingJumpTarget = nil
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        let dy = contentOffset.y - lastOffset
        lastOffset = contentOffset.y
        guard isDragging || isDecelerating else { return }
        if (travel >= 0) != (dy >= 0) { travel = 0 }
        travel += dy
        if contentOffset.y < -readingLine + 8 {
            readerDelegate?.reader(self, isReadingOn: false)
        } else if abs(travel) > 24 {
            readerDelegate?.reader(self, isReadingOn: travel > 0)
            travel = 0
        }
    }

    /// The status bar takes you to the top of the chapter you're in, not of the loaded window.
    func scrollViewShouldScrollToTop(_ scrollView: UIScrollView) -> Bool {
        guard let position = readingPosition(),
            let p = placed.first(where: { $0.layout.index == position.chapter })
        else { return false }
        setContentOffset(CGPoint(x: 0, y: offset(for: p, verse: 1)), animated: true)
        return false
    }

    // MARK: Taps

    /// The tap's delegate: a tap that stops a fling only stops it. It isn't the reader itself,
    /// because a scroll view is also its own pan's delegate. Refused a touch mid-fling, the pan
    /// leaves the reader stuck, and it never scrolls again.
    private final class TapGate: NSObject, UIGestureRecognizerDelegate {
        weak var reader: UIScrollView?

        init(reader: UIScrollView) { self.reader = reader }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            reader?.isDecelerating != true
        }
    }

    @objc private func tapped(_ tap: UITapGestureRecognizer) {
        // Recalling, a tap anywhere shows the next word.
        if recall != nil {
            showNextWord()
            return
        }
        let point = tap.location(in: self)
        guard let p = placed.first(where: { point.y >= $0.y && point.y < $0.maxY }) else {
            readerDelegate?.readerDidTapPage(self)
            return
        }
        let local = CGPoint(x: point.x, y: point.y - p.y)
        for (verse, mark) in p.layout.marks where mark.note {
            if let frame = p.layout.markerFrame(of: verse), frame.insetBy(dx: -14, dy: -14).contains(local) {
                readerDelegate?.reader(self, didTapNoteOf: verse, inChapter: p.layout.index)
                return
            }
        }
        if let verse = p.layout.verse(at: local) {
            readerDelegate?.reader(self, didTapVerse: verse, inChapter: p.layout.index)
        } else {
            readerDelegate?.readerDidTapPage(self)
        }
    }

    // MARK: Recall

    /// Recalls a memorised passage in place (or stops, with `nil`): its words hidden until a
    /// horizontal drag or a tap reveals them, the rest of the text dimmed.
    func setRecall(_ passage: MemorisedPassage?, id: UUID?, letters: Bool, whole: Bool) {
        guard let passage else {
            if recall != nil || recallRequest != nil { endRecall() }
            return
        }
        if let recall, recallID == id {
            if recall.letters != letters {
                recall.letters = letters
                refreshRecall()
            }
            return
        }
        if recallRequest != nil, recallID == id { return }
        endRecall()
        recallID = id
        recallRequest = (passage, letters, whole)
        recallPan.isEnabled = true
        setNeedsLayout()
    }

    private func endRecall() {
        recall = nil
        recallRequest = nil
        recallAhead.removeAll()
        recallStatus = nil
        recallPan.isEnabled = false
        recallLink?.invalidate()
        recallLink = nil
        redrawTiles()
        // VoiceOver reads the passage again.
        accessibilityCache = nil
        UIAccessibility.post(notification: .layoutChanged, argument: nil)
    }

    /// Makes the recall once any of its chapters is placed, and reads it again from new layouts.
    private func bindRecall() {
        guard let passage = recall?.passage ?? recallRequest?.passage,
            placed.contains(where: {
                $0.layout.index >= Int(passage.chapterIndex) && $0.layout.index <= Int(passage.lastChapterIndex)
            }),
            let layouts = recallLayouts(passage)
        else { return }
        if let request = recallRequest {
            if layouts.values.contains(where: { $0.content.status == .pending }) {
                notifyIfPending()
                return
            }
            if !request.whole || layouts.values.contains(where: { $0.content.status != .ready }) {
                // Stay bound to this id so setRecall does not restart an unavailable passage.
                let status = RecallStatus(unavailable: true)
                if recallStatus != status {
                    recallStatus = status
                    readerDelegate?.reader(self, recallChanged: status)
                }
                return
            }
            recallRequest = nil
            recall = RecallSession(passage: request.passage, layouts: layouts, letters: request.letters)
            if recall == nil {
                let status = RecallStatus(unavailable: true)
                if recallStatus != status {
                    recallStatus = status
                    readerDelegate?.reader(self, recallChanged: status)
                }
                return
            }
            #if DEBUG
                // Screenshots and checks without touch (see Store.recallDemo).
                let args = ProcessInfo.processInfo.arguments
                if let i = args.firstIndex(of: "--recall-steps"), i + 1 < args.count, let n = Int(args[i + 1]) {
                    recall?.showPhrases(n)
                }
            #endif
            redrawTiles()
        } else if recall?.rebind(to: layouts) != true {
            return
        }
        refreshRecall()
    }

    /// Every chapter the passage spans, as placed, or typeset here for those not placed yet (a
    /// passage running on below the window), so the whole of it can be recalled.
    private func recallLayouts(_ passage: MemorisedPassage) -> [Int: ChapterLayout]? {
        guard let style = effectiveStyle else { return nil }
        var layouts: [Int: ChapterLayout] = [:]
        for c in Int(passage.chapterIndex)...Int(passage.lastChapterIndex) {
            if let p = placed.first(where: { $0.layout.index == c }) {
                layouts[c] = p.layout
            } else if let layout = recallAhead[c], layout.typography == style, layout.content.status != .pending {
                layouts[c] = layout
            } else {
                let layout = typeset(c, style)
                recallAhead[c] = layout
                layouts[c] = layout
            }
        }
        return layouts
    }

    private func showNextWord() {
        recall?.nextWord()
        refreshRecall()
        animateRecall()
    }

    private func refreshRecall() {
        guard let recall else { return }
        redrawTiles()
        let status = recall.status
        if status != recallStatus {
            recallStatus = status
            // VoiceOver hears the passage once it's all shown.
            accessibilityCache = nil
            readerDelegate?.reader(self, recallChanged: status)
        }
    }

    private func animateRecall() {
        guard recallLink == nil, recall?.animating == true else { return }
        let link = CADisplayLink(target: self, selector: #selector(recallFrame(_:)))
        link.add(to: .main, forMode: .common)
        recallLink = link
    }

    @objc private func recallFrame(_ link: CADisplayLink) {
        let moving = recall?.tick(Float(link.duration), reduceMotion: UIAccessibility.isReduceMotionEnabled) ?? false
        refreshRecall()
        if !moving {
            link.invalidate()
            recallLink = nil
        }
    }

    @objc private func recallPanned(_ pan: UIPanGestureRecognizer) {
        guard let recall else { return }
        let width = effectiveStyle?.column.width ?? bounds.width
        switch pan.state {
        case .began:
            recallTicks.prepare()
            recallLink?.invalidate()
            recallLink = nil
        case .changed:
            let dx = pan.translation(in: self).x
            pan.setTranslation(.zero, in: self)
            if recall.drag(by: dx, width: width) { recallTicks.selectionChanged() }
            refreshRecall()
        case .ended, .cancelled:
            recall.release()
            animateRecall()
        default:
            break
        }
    }

    /// The recall's pan starts only on a sideways drag, and the reader's scrolling waits to see
    /// whether it does.
    private final class RecallGate: NSObject, UIGestureRecognizerDelegate {
        weak var reader: ReaderView?

        init(reader: ReaderView) { self.reader = reader }

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard let reader, reader.recall != nil, let pan = gestureRecognizer as? UIPanGestureRecognizer else {
                return false
            }
            let v = pan.velocity(in: reader)
            return abs(v.x) > abs(v.y)
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer
        ) -> Bool {
            guard let reader, reader.recall != nil else { return false }
            return other === reader.panGestureRecognizer
        }
    }

    @objc private func booksPanned(_ pan: UIPanGestureRecognizer) {
        readerDelegate?.reader(
            self, booksPan: pan.state, translation: pan.translation(in: self).x, velocity: pan.velocity(in: self).x)
    }

    private final class BooksGate: NSObject, UIGestureRecognizerDelegate {
        weak var reader: ReaderView?

        init(reader: ReaderView) { self.reader = reader }

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard let reader, reader.booksGestureEnabled, let pan = gestureRecognizer as? UIPanGestureRecognizer else {
                return false
            }
            let v = pan.velocity(in: reader)
            return v.x > abs(v.y) * 1.5
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer
        ) -> Bool {
            guard let reader else { return false }
            return other === reader.panGestureRecognizer
        }
    }

    // MARK: Accessibility

    override var accessibilityElements: [Any]? {
        get {
            if let accessibilityCache { return accessibilityCache }
            var elements: [UIAccessibilityElement] = []
            for p in placed {
                let layout = p.layout
                var chapter: [UIAccessibilityElement] = []
                for heading in layout.headingElements {
                    let e = UIAccessibilityElement(accessibilityContainer: self)
                    e.accessibilityLabel = heading.text
                    e.accessibilityTraits = .header
                    e.accessibilityFrameInContainerSpace = heading.frame.offsetBy(dx: 0, dy: p.y)
                    chapter.append(e)
                }
                for top in layout.verseTops {
                    guard let text = layout.spokenText(of: top.verse) else { continue }
                    let bands = layout.bands(of: top.verse)
                    guard let first = bands.first else { continue }
                    let e = VerseElement(accessibilityContainer: self)
                    e.reader = self
                    e.chapter = layout.index
                    e.verse = top.verse
                    let ref = VerseRef(book: layout.content.book, chapter: layout.content.chapter, verse: UInt8(top.verse))
                    let reference = rangeLabel(from: ref, to: ref)
                    // The reference is in the hint: spoken when a verse is focused, not before
                    // every verse while reading on.
                    e.accessibilityLabel = "\(top.verse). \(text)"
                    e.accessibilityHint = "\(reference). Double-tap to select."
                    // Recalling, VoiceOver doesn't give the passage away: double-tap shows it word by
                    // word, as a tap does.
                    if let recall, !recall.status.done, recall.contains(chapter: layout.index, verse: top.verse) {
                        e.accessibilityLabel = "\(top.verse). Hidden while recalling"
                        e.accessibilityHint = "Double-tap to show the next word."
                    }
                    e.accessibilityTraits = .staticText
                    e.accessibilityIdentifier = reference
                    e.accessibilityFrameInContainerSpace = bands.dropFirst().reduce(first) { $0.union($1) }
                        .offsetBy(dx: 0, dy: p.y)
                    chapter.append(e)
                }
                elements += chapter.sorted {
                    $0.accessibilityFrameInContainerSpace.minY < $1.accessibilityFrameInContainerSpace.minY
                }
            }
            accessibilityCache = elements
            return elements
        }
        set {}
    }

    private final class VerseElement: UIAccessibilityElement {
        weak var reader: ReaderView?
        var chapter = 0
        var verse = 0

        override func accessibilityActivate() -> Bool {
            guard let reader else { return false }
            if reader.recall != nil {
                reader.showNextWord()
            } else {
                reader.readerDelegate?.reader(reader, didTapVerse: verse, inChapter: chapter)
            }
            return true
        }
    }
}

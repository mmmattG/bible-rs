import UIKit

/// What the reader reports about a recall as it goes.
struct RecallStatus: Equatable {
    var started = false
    var done = false
    /// The translation being read doesn't have the passage.
    var unavailable = false
}

/// A memorised passage being recalled in place, in one chapter or across several. The reader
/// keeps each chapter typeset as for reading; this hides the passage's characters (keeping their
/// place, so nothing moves) and shows them as a horizontal drag or taps reveal them, on from one
/// chapter into the next. The core says where each character appears (`recallPlan`).
@MainActor
final class RecallSession {
    let passage: MemorisedPassage
    var letters: Bool

    /// The passage's part of one chapter, as typeset there.
    struct Slice {
        let text: ChapterLayout.RecallText
        /// Where the slice's verses start in `plan.verses`.
        var offset = 0
    }

    private(set) var plan: RecallPlan
    /// Each chapter's layout the passage was read from: a new one (new type or width) needs a new
    /// plan. And the passage's part of each (none where a layout has none of its verses).
    private var layouts: [Int: ChapterLayout]
    private var slices: [Int: Slice] = [:]

    private(set) var position: Float = 0
    private var velocity: Float = 0
    private var target: Float?

    /// Text that isn't being recalled is dimmed this much.
    nonisolated static let dim: CGFloat = 0.28

    /// The chapters the passage spans, first to last.
    var chapters: ClosedRange<Int> { Int(passage.chapterIndex)...Int(passage.lastChapterIndex) }

    /// `layouts` has every chapter in `chapters`.
    init?(passage: MemorisedPassage, layouts: [Int: ChapterLayout], letters: Bool) {
        self.passage = passage
        self.letters = letters
        let chapters = Int(passage.chapterIndex)...Int(passage.lastChapterIndex)
        guard chapters.allSatisfy({ layouts[$0] != nil }) else { return nil }
        self.layouts = layouts.filter { chapters.contains($0.key) }
        plan = recallPlan(verses: [])
        for (c, layout) in self.layouts {
            slices[c] = slice(of: layout)
        }
        guard !slices.isEmpty else { return nil }
        replan()
    }

    func isBound(to layout: ChapterLayout) -> Bool { layouts[layout.index] === layout }

    /// The verse is part of the passage.
    func contains(chapter: Int, verse: Int) -> Bool {
        guard chapters.contains(chapter) else { return false }
        if chapter == chapters.lowerBound && verse < Int(passage.first.verse) { return false }
        if chapter == chapters.upperBound && verse > Int(passage.last.verse) { return false }
        return true
    }

    /// Reads the passage again from any chapter newly typeset in `layouts`, keeping how far it is
    /// revealed; `true` if any was.
    @discardableResult
    func rebind(to layouts: [Int: ChapterLayout]) -> Bool {
        var changed = false
        for c in chapters {
            guard let layout = layouts[c], !isBound(to: layout) else { continue }
            self.layouts[c] = layout
            slices[c] = slice(of: layout)
            changed = true
        }
        guard changed else { return false }
        replan()
        position = min(position, plan.end)
        return true
    }

    /// The passage's verses in `layout`'s chapter: from its first verse in the first chapter (verse
    /// 1 in the others) to its last verse in the last chapter (the chapter's end in the others).
    private func slice(of layout: ChapterLayout) -> Slice? {
        let c = layout.index
        let first = c == chapters.lowerBound ? Int(passage.first.verse) : 1
        let last = c == chapters.upperBound ? Int(passage.last.verse) : layout.verseCount
        guard let text = layout.recallText(first: first, last: last) else { return nil }
        return Slice(text: text)
    }

    /// One plan for the whole passage, its chapters' verses in order.
    private func replan() {
        var verses: [RecallVerse] = []
        for c in chapters {
            guard var slice = slices[c] else { continue }
            slice.offset = verses.count
            slices[c] = slice
            verses += slice.text.verses
        }
        plan = recallPlan(verses: verses)
    }

    // MARK: Where the reveal is

    /// How far the reveal has gone.
    var shown: Float { position }

    var status: RecallStatus {
        RecallStatus(started: position > 0.01, done: shown >= plan.end - 0.01)
    }

    private var stops: [Float] { [0] + plan.phrases.map(\.stop) }

    func amount(_ place: Float) -> CGFloat {
        let t = min(max((shown - place) / plan.soft, 0), 1)
        return CGFloat(t * t * (3 - 2 * t))
    }

    // MARK: Moving it

    /// Moves the reveal by `dx` points of a drag across a column `width` wide; `true` when it
    /// crosses a phrase's end.
    @discardableResult
    func drag(by dx: CGFloat, width: CGFloat) -> Bool {
        let before = stops.filter { $0 <= shown + 0.01 }.count
        position = min(max(position + Float(dx / max(width, 200)) * plan.end, 0), plan.end)
        target = nil
        return stops.filter { $0 <= shown + 0.01 }.count != before
    }

    /// The drag ended: spring back to the end of the last word it fully showed, never further
    /// (as the core's `Reveal::settle`), without the drag's momentum carrying it on first.
    func release() {
        velocity = 0
        target = ([0] + plan.wordRests).last { $0 <= position + 0.05 } ?? 0
    }

    /// Shows the next word.
    func nextWord() {
        let from = target ?? shown
        target = plan.wordRests.first { $0 > from + 0.05 } ?? plan.end
    }

    #if DEBUG
        func showPhrases(_ n: Int) {
            position = stops[min(max(n, 0), stops.count - 1)]
            target = nil
        }
    #endif

    func reset() {
        target = 0
    }

    var animating: Bool { target != nil }

    /// Advances the spring `dt` seconds; `false` once it rests.
    func tick(_ dt: Float, reduceMotion: Bool) -> Bool {
        guard let target else { return false }
        if reduceMotion {
            position = target
            self.target = nil
            return false
        }
        let dt = min(dt, 1 / 30)
        let stiffness: Float = 230
        let damping = 2 * stiffness.squareRoot() * 0.92
        velocity += (stiffness * (target - position) - damping * velocity) * dt
        position += velocity * dt
        if abs(target - position) < 0.01 && abs(velocity) < 0.05 {
            position = target
            velocity = 0
            self.target = nil
            return false
        }
        return true
    }

    // MARK: Drawing

    /// What a chapter draws of the passage: where it is in the chapter's storage, its runs and
    /// its rules; `nil` if the passage isn't in that chapter.
    func drawing(of chapter: Int) -> (range: NSRange, runs: [(chars: NSRange, alpha: CGFloat)], rules: [(rect: CGRect, alpha: CGFloat)])? {
        guard let slice = slices[chapter] else { return nil }
        return (slice.text.range, runs(slice), rules(slice))
    }

    /// The verses of the passage's plan that a slice holds.
    private func verses(_ slice: Slice) -> ArraySlice<RecallVersePlan> {
        let end = min(slice.offset + slice.text.verses.count, plan.verses.count)
        return plan.verses[min(slice.offset, end)..<end]
    }

    /// A slice's storage, in runs of characters to draw at one opacity: verse numbers and spaces
    /// fully, words as far as the reveal shows them (first letters as hints, with `letters`). A
    /// hidden run has opacity 0.
    private func runs(_ slice: Slice) -> [(chars: NSRange, alpha: CGFloat)] {
        let text = slice.text
        var out: [(NSRange, CGFloat)] = []
        func add(_ location: Int, _ length: Int, _ alpha: CGFloat) {
            let a = (alpha * 32).rounded() / 32
            if let last = out.last, NSMaxRange(last.0) == location, last.1 == a {
                out[out.count - 1].0.length += length
            } else if length > 0 {
                out.append((NSRange(location: location, length: length), a))
            }
        }
        var at = text.range.location
        for (v, verse) in verses(slice).enumerated() {
            for (i, place) in verse.places.enumerated() {
                let location = text.locations[v][i]
                let length = text.lengths[v][i]
                if location > at { add(at, location - at, 1) }
                var alpha: CGFloat = 1
                if place >= 0 {
                    let a = amount(place)
                    alpha = letters && verse.firstLetters[i] ? 0.45 + 0.55 * a : a
                }
                add(location, length, alpha)
                at = location + length
            }
        }
        if NSMaxRange(text.range) > at { add(at, NSMaxRange(text.range) - at, 1) }
        return out
    }

    /// The faint rules standing for hidden letters, each with how strongly it shows (chapter
    /// coordinates).
    private func rules(_ slice: Slice) -> [(rect: CGRect, alpha: CGFloat)] {
        guard letters else { return [] }
        let text = slice.text
        var out: [(CGRect, CGFloat)] = []
        for (v, verse) in verses(slice).enumerated() {
            for (i, place) in verse.places.enumerated() where place >= 0 && !verse.firstLetters[i] {
                let a = amount(place)
                guard let r = text.rules[v][i], a < 1 else { continue }
                out.append((r, 1 - a))
            }
        }
        return out
    }
}

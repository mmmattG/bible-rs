import Foundation
import Observation
import UIKit
import os

/// The reader's preferences, saved in the study database (under the "ios" setting) as JSON.
struct ReaderSettings: Codable, Equatable {
    var translation = "kjv"
    var appearance = Appearance.system
    /// Points at the default Dynamic Type size.
    var textSize: Double = 18
    var lineSpacing: Double = 1.6
    var redLetters = true
    var verseNumbers = true
    var versePerLine = false
    var headings = true
    var wholeWords = false
    var bookLayout = BookLayout.allBooks
    var memoryOrder = MemorySort.priority
    /// Default hint mode for passages that haven't been recalled yet (recalled passages keep what they last used).
    var recallHints = true
    /// Study Library (beta): sync notes, highlights, bookmarks and plans through this app's
    /// iCloud Drive folder, or a folder chosen in Files. Off until the reader turns it on.
    var studyLibrary = false

    static let textSizes: ClosedRange<Double> = 14...32
    static let lineSpacings: ClosedRange<Double> = 1.3...2.0

    init() {}

    /// Settings saved by an older or newer build decode too: anything missing keeps its default.
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let d = ReaderSettings()
        func value<T: Decodable>(_ key: CodingKeys, _ fallback: T) -> T {
            ((try? c.decodeIfPresent(T.self, forKey: key)) ?? nil) ?? fallback
        }
        translation = value(.translation, d.translation)
        appearance = value(.appearance, d.appearance)
        textSize = value(.textSize, d.textSize).clamped(to: Self.textSizes)
        lineSpacing = value(.lineSpacing, d.lineSpacing).clamped(to: Self.lineSpacings)
        redLetters = value(.redLetters, d.redLetters)
        verseNumbers = value(.verseNumbers, d.verseNumbers)
        versePerLine = value(.versePerLine, d.versePerLine)
        headings = value(.headings, d.headings)
        wholeWords = value(.wholeWords, d.wholeWords)
        bookLayout = value(.bookLayout, d.bookLayout)
        memoryOrder = value(.memoryOrder, d.memoryOrder)
        recallHints = value(.recallHints, d.recallHints)
        studyLibrary = value(.studyLibrary, d.studyLibrary)
    }
}

extension Comparable {
    func clamped(to range: ClosedRange<Self>) -> Self { min(max(self, range.lowerBound), range.upperBound) }
}

/// A chapter (0–1188 in the canonical grid) and verse.
struct Position: Equatable {
    var chapter: Int
    var verse: Int
}

/// A request for the reader to move.
struct JumpRequest: Equatable {
    let id = UUID()
    var chapter: Int
    var verse: Int
    var animated = false
    var flash = false
}

/// The memorised passages being recalled, one after another in the reader.
struct RecallRun: Equatable {
    /// New for each passage shown, so the reader hides it afresh even when it comes round again.
    let id = UUID()
    var queue: [MemorisedPassage]
    var index = 0
    /// The translation being read has all of the passage, so it can be recalled and graded.
    var whole = true
    var status = RecallStatus()
    /// First letters hint at hidden words, rather than nothing showing.
    var hints: Bool
    /// Some of the passage has been revealed in this attempt, even if hidden again since.
    var everStarted = false
    /// Hints showed while some of it was revealed, so the grade is logged as hinted.
    var usedHints = false
    /// Started from Memory, so ending it goes back there.
    var returnToMemory: Bool
    /// Just the one passage tapped: any grade returns to Memory rather than repeating Again.
    var single: Bool

    var passage: MemorisedPassage { queue[index] }
}

extension MemorisedPassage {
    /// The same version being memorised, rather than a replacement at the same first verse.
    func isVersion(of other: MemorisedPassage) -> Bool {
        first == other.first && last == other.last && translation == other.translation && created == other.created
            && version == other.version
    }
}

enum Sheet: Identifiable, Equatable {
    case search, settings, study
    /// Study, opened on Memory.
    case memory
    case note(VerseRef)

    var id: String {
        switch self {
        case .search: "search"
        case .settings: "settings"
        case .study: "study"
        case .memory: "memory"
        case .note(let v): "note-\(v.book)-\(v.chapter)-\(v.verse)"
        }
    }
}

@MainActor
@Observable
final class Store {
    @ObservationIgnored let bible: Bible
    @ObservationIgnored let bookList: [BookInfo]
    @ObservationIgnored let sections: [BibleSection]
    private(set) var translations: [TranslationInfo]

    var settings: ReaderSettings {
        didSet {
            guard settings != oldValue else { return }
            if settings.translation != oldValue.translation { translationChanged() }
            if settings.studyLibrary != oldValue.studyLibrary { studyLibraryToggled() }
            scheduleSave()
        }
    }

    /// Where the reader is; the reader view reports it as you scroll.
    private(set) var position: Position
    private(set) var jump: JumpRequest?
    var selection: VerseSelection?
    /// Bumped whenever highlights, notes or bookmarks change.
    private(set) var marksVersion = 0
    /// Whether the user has configured API keys (stored in device-local Keychain, never bundled).
    private(set) var hasESVKey = false
    private(set) var hasNLTKey = false
    private(set) var hasAPIBibleKey = false
    private(set) var hasYouVersionKey = false
    /// Advances when an online chapter finishes fetching/failing or online settings change.
    private(set) var onlineVersion: UInt64 = 0
    /// Status of the chapter currently at the reading line (for loading/offline/error controls).
    private(set) var chapterStatus: ChapterStatus = .ready
    var sheet: Sheet?
    var booksOpen = false
    var barsHidden = false
    private(set) var toast: String?
    private(set) var recall: RecallRun?

    @ObservationIgnored private var saveTask: Task<Void, Never>?
    @ObservationIgnored private var toastTask: Task<Void, Never>?
    @ObservationIgnored private var onlineWaitTask: Task<Void, Never>?

    /// Study Library (beta) status shown in Settings.
    private(set) var studyLibraryLabel = "Off"
    /// The folder chosen in Files, or nil for the app's own iCloud folder.
    private(set) var studyLibraryFolder: String?
    private(set) var studyLibraryDetail: String?
    private(set) var studyLibrarySyncing = false
    @ObservationIgnored private var studyLibraryTask: Task<Void, Never>?
    @ObservationIgnored private var studyLibraryDebounce: Task<Void, Never>?
    @ObservationIgnored private var studyLibraryPoll: Task<Void, Never>?
    @ObservationIgnored private var studyLibraryRetry: Task<Void, Never>?
    @ObservationIgnored private var iCloudQuery: NSMetadataQuery?
    @ObservationIgnored private var iCloudQueryObservers: [NSObjectProtocol] = []
    @ObservationIgnored private var identityObserver: NSObjectProtocol?
    @ObservationIgnored private var queryDidGather = false
    @ObservationIgnored private var lastSyncedAt: Date?
    @ObservationIgnored private var studyLibraryQueued = false
    /// Incremented when sync is turned off so an older background pass cannot clear a newer one.
    @ObservationIgnored private var studyLibraryGeneration: UInt64 = 0

    init() {
        let bible = Self.openBible()
        let isUITest = ProcessInfo.processInfo.arguments.contains("--uitest")
        if !isUITest {
            if let esvKey = Keychain.load(account: Keychain.esvAPIKeyAccount) {
                try? bible.setEsvApiKey(key: esvKey)
            } else {
                try? bible.clearEsvApiKey()
            }
            if let nltKey = Keychain.load(account: Keychain.nltAPIKeyAccount) {
                bible.setOnlineApiKey(provider: .nlt, key: nltKey)
            }
            if let apiBibleKey = Keychain.load(account: Keychain.apiBibleAPIKeyAccount) {
                bible.setOnlineApiKey(provider: .apiBible, key: apiBibleKey)
            }
            if let youVersionKey = Keychain.load(account: Keychain.youVersionAPIKeyAccount) {
                bible.setOnlineApiKey(provider: .youVersion, key: youVersionKey)
            }
        } else {
            try? bible.clearEsvApiKey()
        }
        let bookList = books()
        let translations = bible.translations()
        var settings = ReaderSettings()
        var position = Position(chapter: Int(bookList[42].firstChapter), verse: 1)
        if let json = bible.setting(key: "ios"), let saved = try? JSONDecoder().decode(Saved.self, from: Data(json.utf8)) {
            settings = saved.settings ?? settings
            if let chapter = saved.chapter, (0..<ReaderView.chapterCount).contains(chapter) {
                position = Position(chapter: chapter, verse: max(saved.verse ?? 1, 1))
            }
        }
        if !translations.contains(where: { $0.id == settings.translation }) {
            settings.translation = translations.first?.id ?? "kjv"
        }
        self.bible = bible
        self.bookList = bookList
        sections = bibleSections()
        self.translations = translations
        self.hasESVKey = bible.hasEsvApiKey()
        self.hasNLTKey = bible.hasOnlineApiKey(provider: .nlt)
        self.hasAPIBibleKey = bible.hasOnlineApiKey(provider: .apiBible)
        self.hasYouVersionKey = bible.hasOnlineApiKey(provider: .youVersion)
        self.onlineVersion = bible.onlineVersion()
        self.settings = settings
        self.position = position
        jump = JumpRequest(chapter: position.chapter, verse: position.verse)
        if ProcessInfo.processInfo.arguments.contains("--open-settings") {
            sheet = .settings
        }
        if isUITest {
            StudyLibrary.chosen = Self.uiTestStudyLibraryFolder()
        }
        studyLibraryFolder = StudyLibrary.chosen?.name
        if settings.studyLibrary {
            startStudyLibrary()
        }
        #if DEBUG
            if ProcessInfo.processInfo.arguments.contains("--recall-demo") { recallDemo() }
        #endif
    }

    #if DEBUG
        /// Screenshots and checks without touch: memorises John 3:16–17 and recalls it.
        private func recallDemo() {
            let first = VerseRef(book: 42, chapter: 3, verse: 16)
            let last = VerseRef(book: 42, chapter: 3, verse: 17)
            if bible.memorisedAt(verse: first) == nil {
                try? bible.memorise(first: first, last: last, translation: settings.translation)
            }
            guard let m = bible.memorisedAt(verse: first) else { return }
            recall = run([m], returnToMemory: false, single: true)
            showRecalled()
        }
    #endif

    /// The study database and imported texts live in Application Support. If that can't be
    /// opened the reader still works, keeping study data in a temporary folder.
    private static func openBible() -> Bible {
        let fm = FileManager.default
        let support = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        var dir = support.appendingPathComponent("bible-rs", isDirectory: true)
        let arguments = ProcessInfo.processInfo.arguments
        if arguments.contains("--uitest") {
            // UI tests start from nothing (unless relaunching) and leave your notes alone.
            dir = fm.temporaryDirectory.appendingPathComponent("bible-rs-uitest", isDirectory: true)
            if !arguments.contains("--keep-data") { try? fm.removeItem(at: dir) }
        }
        try? fm.createDirectory(at: dir, withIntermediateDirectories: true)
        do {
            return try Bible(dataDir: dir.path)
        } catch {
            Log.app.error("Couldn't open \(dir.path, privacy: .public): \(error.localizedDescription, privacy: .public)")
            let tmp = fm.temporaryDirectory.appendingPathComponent("bible-rs", isDirectory: true)
            try? fm.createDirectory(at: tmp, withIntermediateDirectories: true)
            return try! Bible(dataDir: tmp.path)
        }
    }

    // MARK: Text

    var translation: TranslationInfo? { translations.first { $0.id == settings.translation } }

    var contentOptions: ContentOptions {
        ContentOptions(
            versePerLine: settings.versePerLine, headings: settings.headings, verseNumbers: settings.verseNumbers)
    }

    /// Decodes the translation and builds its search text off the main thread.
    func warm() {
        let bible = bible
        let ids = [settings.translation]
        Task.detached(priority: .utility) { bible.warm(translations: ids) }
    }

    private func translationChanged() {
        selection = nil
        onlineWaitTask?.cancel()
        onlineWaitTask = nil
        chapterStatus = .ready
        // Another translation's words: the recall starts the passage over.
        if let old = recall {
            var restarted = run(old.queue, index: old.index, returnToMemory: old.returnToMemory, single: old.single)
            restarted.hints = old.hints
            restarted.everStarted = old.everStarted
            restarted.usedHints = old.usedHints
            recall = restarted
        }
        warm()
    }

    // MARK: Online translations

    /// A local (offline-capable) translation to fall back to when offline or removing an online translation.
    var localFallbackTranslation: TranslationInfo? {
        translations.first { $0.id == "kjv" && $0.origin != .online }
            ?? translations.first { $0.origin != .online }
    }

    var onlineTranslations: [TranslationInfo] {
        translations.filter { $0.origin == .online }
    }

    var hasNLT: Bool { translations.contains { $0.provider == .nlt } }
    var hasNET: Bool { translations.contains { $0.provider == .net } }

    func hasAPIKey(for provider: OnlineProvider) -> Bool {
        switch provider {
        case .esv: hasESVKey
        case .nlt: hasNLTKey
        case .net: false
        case .apiBible: hasAPIBibleKey
        case .youVersion: hasYouVersionKey
        }
    }

    func installedBibles(for provider: OnlineProvider) -> [TranslationInfo] {
        translations.filter { $0.provider == provider }
    }

    func isRemoteBibleAdded(id: String, provider: OnlineProvider) -> Bool {
        translations.contains { $0.provider == provider && $0.remoteId == id }
    }

    private func refreshOnlineState() {
        translations = bible.translations()
        hasESVKey = bible.hasEsvApiKey()
        hasNLTKey = bible.hasOnlineApiKey(provider: .nlt)
        hasAPIBibleKey = bible.hasOnlineApiKey(provider: .apiBible)
        hasYouVersionKey = bible.hasOnlineApiKey(provider: .youVersion)
        if !translations.contains(where: { $0.id == settings.translation }) {
            settings.translation = localFallbackTranslation?.id ?? translations.first?.id ?? "kjv"
        }
        onlineVersion = bible.onlineVersion()
    }

    /// Saves the user's ESV API key to iOS Keychain and enables ESV in memory.
    @discardableResult
    func setESVAPIKey(_ rawKey: String) -> Bool {
        let trimmed = rawKey.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            clearESVAPIKey()
            return true
        }
        let wasConfigured = hasESVKey
        let isUITest = ProcessInfo.processInfo.arguments.contains("--uitest")
        do {
            if !isUITest {
                try Keychain.save(trimmed, account: Keychain.esvAPIKeyAccount)
            }
            try bible.setEsvApiKey(key: trimmed)
        } catch {
            show("Couldn’t save ESV key: \(error.localizedDescription)")
            return false
        }
        refreshOnlineState()
        show(wasConfigured ? "ESV key updated" : "ESV added to translations")
        return true
    }

    /// Deletes the ESV API key from Keychain, removes ESV from the picker, and clears cached text.
    func clearESVAPIKey() {
        let isUITest = ProcessInfo.processInfo.arguments.contains("--uitest")
        if !isUITest {
            do {
                try Keychain.delete(account: Keychain.esvAPIKeyAccount)
            } catch {
                show("Couldn’t clear ESV key: \(error.localizedDescription)")
                return
            }
        }
        onlineWaitTask?.cancel()
        onlineWaitTask = nil
        try? bible.clearEsvApiKey()
        refreshOnlineState()
        show("ESV key removed")
    }

    /// Enables or disables the NLT online translation (works without a key; optional key raises limits).
    func setNLTEnabled(_ enabled: Bool) {
        do {
            if enabled {
                _ = try bible.addNlt()
                refreshOnlineState()
                show("NLT added to translations")
            } else if let nlt = translations.first(where: { $0.provider == .nlt }) {
                try bible.removeOnlineTranslation(id: nlt.id)
                refreshOnlineState()
                show("NLT removed")
            }
        } catch {
            show("Couldn’t update NLT: \(error.localizedDescription)")
        }
    }

    /// Saves an optional NLT API key to Keychain (raising rate limits) and enables NLT if needed.
    @discardableResult
    func setNLTAPIKey(_ rawKey: String) -> Bool {
        let trimmed = rawKey.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            clearNLTAPIKey()
            return true
        }
        let isUITest = ProcessInfo.processInfo.arguments.contains("--uitest")
        do {
            if !isUITest {
                try Keychain.save(trimmed, account: Keychain.nltAPIKeyAccount)
            }
            bible.setOnlineApiKey(provider: .nlt, key: trimmed)
            if !hasNLT {
                _ = try bible.addNlt()
            }
        } catch {
            show("Couldn’t save NLT key: \(error.localizedDescription)")
            return false
        }
        refreshOnlineState()
        show("NLT key saved")
        return true
    }

    /// Removes the optional NLT API key from Keychain (NLT continues working anonymously if enabled).
    func clearNLTAPIKey() {
        let isUITest = ProcessInfo.processInfo.arguments.contains("--uitest")
        if !isUITest {
            do {
                try Keychain.delete(account: Keychain.nltAPIKeyAccount)
            } catch {
                show("Couldn’t clear NLT key: \(error.localizedDescription)")
                return
            }
        }
        bible.setOnlineApiKey(provider: .nlt, key: "")
        refreshOnlineState()
        show("NLT key removed")
    }

    /// Enables or disables the NET Bible online translation (no key required).
    func setNETEnabled(_ enabled: Bool) {
        do {
            if enabled {
                _ = try bible.addNet()
                refreshOnlineState()
                show("NET added to translations")
            } else if let net = translations.first(where: { $0.provider == .net }) {
                try bible.removeOnlineTranslation(id: net.id)
                refreshOnlineState()
                show("NET removed")
            }
        } catch {
            show("Couldn’t update NET: \(error.localizedDescription)")
        }
    }

    /// Saves a Keychain API key for a catalog provider (YouVersion Platform or API.Bible).
    @discardableResult
    func setOnlineAPIKey(_ rawKey: String, for provider: OnlineProvider) -> Bool {
        if provider == .esv { return setESVAPIKey(rawKey) }
        if provider == .nlt { return setNLTAPIKey(rawKey) }
        guard let account = Keychain.account(for: provider) else { return false }
        let trimmed = rawKey.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            clearOnlineAPIKey(for: provider)
            return true
        }
        let isUITest = ProcessInfo.processInfo.arguments.contains("--uitest")
        if !isUITest {
            do {
                try Keychain.save(trimmed, account: account)
            } catch {
                show("Couldn’t save key: \(error.localizedDescription)")
                return false
            }
        }
        bible.setOnlineApiKey(provider: provider, key: trimmed)
        refreshOnlineState()
        show(provider == .youVersion ? "YouVersion key saved" : "API.Bible key saved")
        return true
    }

    /// Deletes a provider's Keychain API key and removes all translations backed by it.
    func clearOnlineAPIKey(for provider: OnlineProvider) {
        if provider == .esv {
            clearESVAPIKey()
            return
        }
        if provider == .nlt {
            clearNLTAPIKey()
            return
        }
        guard let account = Keychain.account(for: provider) else { return }
        let isUITest = ProcessInfo.processInfo.arguments.contains("--uitest")
        if !isUITest {
            do {
                try Keychain.delete(account: account)
            } catch {
                show("Couldn’t clear key: \(error.localizedDescription)")
                return
            }
        }
        onlineWaitTask?.cancel()
        onlineWaitTask = nil
        try? bible.removeOnlineProvider(provider: provider)
        refreshOnlineState()
        show(provider == .youVersion ? "YouVersion key removed" : "API.Bible key removed")
    }

    /// Fetches the catalog of Bibles accessible with the user's YouVersion Platform or API.Bible key.
    func listRemoteBibles(for provider: OnlineProvider, draftKey: String? = nil) async throws -> [RemoteBibleInfo] {
        guard let account = Keychain.account(for: provider) else { return [] }
        let key: String
        if let draft = draftKey?.trimmingCharacters(in: .whitespacesAndNewlines), !draft.isEmpty {
            guard setOnlineAPIKey(draft, for: provider) else { return [] }
            key = draft
        } else if let stored = Keychain.load(account: account) {
            key = stored
        } else {
            throw NSError(
                domain: "dev.bible-rs.ios", code: 1,
                userInfo: [NSLocalizedDescriptionKey: "Save your API key first."]
            )
        }
        let bible = bible
        return try await Task.detached(priority: .userInitiated) { () throws -> [RemoteBibleInfo] in
            switch provider {
            case .youVersion:
                return try bible.listYouversionBibles(key: key, language: "eng")
            case .apiBible:
                return try bible.listApiBibleBibles(key: key, language: "eng")
            default:
                return []
            }
        }.value
    }

    /// Activates or removes a Bible chosen from YouVersion Platform or API.Bible.
    func toggleRemoteBible(_ remote: RemoteBibleInfo, provider: OnlineProvider) {
        do {
            if let existing = translations.first(where: { $0.provider == provider && $0.remoteId == remote.id }) {
                try bible.removeOnlineTranslation(id: existing.id)
                refreshOnlineState()
                show("\(remote.abbrev) removed")
            } else {
                let id: String
                switch provider {
                case .youVersion:
                    id = try bible.addYouversionBible(
                        bibleId: remote.id, abbrev: remote.abbrev, name: remote.name, copyright: remote.copyright)
                case .apiBible:
                    id = try bible.addApiBible(
                        bibleId: remote.id, abbrev: remote.abbrev, name: remote.name, copyright: remote.copyright)
                default:
                    return
                }
                refreshOnlineState()
                settings.translation = id
                show("\(remote.abbrev) added to translations")
            }
        } catch {
            show("Couldn’t update \(remote.abbrev): \(error.localizedDescription)")
        }
    }

    func removeOnlineTranslation(id: String) {
        let abbrev = translations.first { $0.id == id }?.abbrev ?? id
        do {
            try bible.removeOnlineTranslation(id: id)
            refreshOnlineState()
            show("\(abbrev) removed")
        } catch {
            show("Couldn’t remove \(abbrev): \(error.localizedDescription)")
        }
    }

    /// Reports that an online chapter is visible to the reader (API.Bible FUMS).
    func markChapterDisplayed(_ chapter: Int) {
        guard translation?.origin == .online else { return }
        bible.markChapterDisplayed(translation: settings.translation, index: UInt16(chapter))
    }

    /// Waits off the main thread for an in-flight online chapter fetch to complete or fail.
    func waitForOnlineChapters(since version: UInt64) {
        let current = bible.onlineVersion()
        if current != version {
            if current != onlineVersion {
                translations = bible.translations()
                onlineVersion = current
            }
            return
        }
        guard onlineWaitTask == nil else { return }
        let bible = bible
        onlineWaitTask = Task.detached(priority: .userInitiated) { [weak self] in
            var next = version
            for _ in 0..<15 {
                guard !Task.isCancelled else { break }
                next = bible.waitOnlineUpdate(since: version, timeoutMs: 2_000)
                if next != version { break }
            }
            await MainActor.run { [weak self] in
                guard let self else { return }
                self.onlineWaitTask = nil
                if next != self.onlineVersion {
                    self.translations = self.bible.translations()
                    self.onlineVersion = next
                }
            }
        }
    }

    func updateChapterStatus(_ status: ChapterStatus) {
        guard chapterStatus != status else { return }
        chapterStatus = status
    }

    func retryCurrentChapter() {
        bible.retryChapter(translation: settings.translation, index: UInt16(position.chapter))
        onlineVersion = bible.onlineVersion()
    }

    func switchToLocalTranslation() {
        guard let fallback = localFallbackTranslation else { return }
        settings.translation = fallback.id
    }

    // MARK: Books and chapters

    func book(of chapter: Int) -> BookInfo {
        bookList.last { Int($0.firstChapter) <= chapter } ?? bookList[0]
    }

    func section(of book: BookInfo) -> BibleSection {
        sections.first { $0.contains(book) } ?? sections[0]
    }

    func ref(chapter: Int, verse: Int) -> VerseRef {
        let book = book(of: chapter)
        return VerseRef(book: book.index, chapter: UInt8(chapter - Int(book.firstChapter) + 1), verse: UInt8(verse))
    }

    var title: String { chapterLabel(index: UInt16(position.chapter)) }

    // MARK: Moving

    /// Goes where the reader asked, which ends a recall, even one in the same chapter.
    func go(to chapter: Int, verse: Int = 1, flash: Bool = false, animated: Bool = false) {
        recall = nil
        move(to: chapter, verse: verse, flash: flash, animated: animated)
    }

    private func move(to chapter: Int, verse: Int, flash: Bool = false, animated: Bool = false) {
        selection = nil
        barsHidden = false
        position = Position(chapter: chapter, verse: verse)
        jump = JumpRequest(chapter: chapter, verse: verse, animated: animated, flash: flash)
        scheduleSave()
    }

    func go(to reference: Reference) {
        go(to: Int(reference.chapterIndex), verse: Int(reference.verse ?? 1), flash: reference.verse != nil)
    }

    func reached(_ chapter: Int, verse: Int) {
        let next = Position(chapter: chapter, verse: verse)
        guard next != position else { return }
        position = next
        scheduleSave()
    }

    // MARK: Selection

    func tap(verse: Int, chapter: Int) {
        guard recall == nil else { return }
        barsHidden = false
        let picked = SelectedVerse(chapter: chapter, verse: verse)
        let bookIndex = book(of: chapter).index
        // Verses across chapters of one book; a verse in another book starts afresh.
        if var s = selection, s.book == bookIndex {
            if s.verses.contains(picked) { s.verses.remove(picked) } else { s.verses.insert(picked) }
            selection = s.verses.isEmpty ? nil : s
        } else {
            selection = VerseSelection(book: bookIndex, verses: [picked])
        }
    }

    func tapPage() {
        if selection != nil {
            selection = nil
        } else {
            barsHidden.toggle()
        }
    }

    var selectedRefs: [VerseRef] {
        selectedVerses.map { ref(chapter: $0.chapter, verse: $0.verse) }
    }

    private var selectedVerses: [SelectedVerse] { selection?.verses.sorted() ?? [] }

    /// The selected verses run on without a gap, across a chapter's end too.
    private var selectionContiguous: Bool {
        let verses = selectedVerses
        return zip(verses, verses.dropFirst()).allSatisfy { a, b in
            if a.chapter == b.chapter { return b.verse == a.verse + 1 }
            return b.chapter == a.chapter + 1 && b.verse == 1 && a.verse == lastVerse(of: a.chapter)
        }
    }

    /// The chapter's last verse in the translation being read.
    private func lastVerse(of chapter: Int) -> Int {
        bible.chapter(translation: settings.translation, index: UInt16(chapter), options: contentOptions)
            .blocks.flatMap(\.runs).map { Int($0.verse) }.max() ?? 0
    }

    /// "John 3:16", "John 3:16–18", "John 3:16–4:2", or "John 3:16, 18, 4:2".
    var selectionLabel: String {
        let refs = selectedRefs
        guard let first = refs.first, let last = refs.last else { return "" }
        if selectionContiguous { return rangeLabel(from: first, to: last) }
        var parts = [rangeLabel(from: first, to: first)]
        for (previous, ref) in zip(refs, refs.dropFirst()) {
            parts.append(ref.chapter == previous.chapter ? "\(ref.verse)" : "\(ref.chapter):\(ref.verse)")
        }
        return parts.joined(separator: ", ")
    }

    var selectionMarks: [VerseMarks] {
        guard let s = selection else { return [] }
        return s.chapters.flatMap { chapter in
            let verses = s.verses(in: chapter)
            return bible.marks(translation: settings.translation, chapter: UInt16(chapter))
                .filter { verses.contains(Int($0.verse)) }
        }
    }

    func highlightSelection(_ color: HighlightColor?) {
        study { for ref in selectedRefs { try bible.setHighlight(verse: ref, color: color) } }
        selection = nil
    }

    func toggleBookmarkOnSelection() {
        let refs = selectedRefs
        let on = selectionMarks.filter(\.bookmark).count < refs.count
        study { for ref in refs { try bible.setBookmark(verse: ref, on: on) } }
        show(on ? (refs.count == 1 ? "Bookmarked" : "Bookmarked \(refs.count) verses") : "Bookmark removed")
        selection = nil
    }

    func noteOnSelection() {
        guard let first = selectedRefs.first else { return }
        sheet = .note(first)
    }

    /// The selected verses as text with their reference, as the Mac copies them.
    var selectionText: String {
        (try? bible.copyText(translation: settings.translation, verses: selectedRefs)) ?? ""
    }

    func copySelection() {
        let text = selectionText
        guard !text.isEmpty else {
            show("Chapter isn’t loaded yet")
            return
        }
        UIPasteboard.general.string = text
        show("Copied \(selectionLabel)")
        selection = nil
    }

    // MARK: Memorising

    /// The memorised passages the selection touches.
    private var selectionPassages: [MemorisedPassage] {
        var out: [MemorisedPassage] = []
        for ref in selectedRefs {
            if let m = bible.memorisedAt(verse: ref), !out.contains(where: { $0.first == m.first }) { out.append(m) }
        }
        return out
    }

    var selectionMemorised: Bool { !selectionPassages.isEmpty }

    /// Memorises the selected verses, or stops memorising them.
    func memoriseSelection() {
        let refs = selectedRefs
        guard let first = refs.first, let last = refs.last else { return }
        // A selection touching passages already memorised stops them, never resets them.
        let memorised = selectionPassages
        if !memorised.isEmpty {
            if study({ for m in memorised { try bible.forget(first: m.first) } }) {
                show("Stopped memorising \(memorised.map(\.reference).joined(separator: ", "))")
            }
            selection = nil
            return
        }
        guard selectionContiguous else {
            show("Select verses next to each other")
            return
        }
        let label = rangeLabel(from: first, to: last)
        if study({ try bible.memorise(first: first, last: last, translation: settings.translation) }) {
            show("Memorising \(label)")
        }
        selection = nil
    }

    func memorisedPassages(_ sort: MemorySort) -> [MemorisedPassage] {
        bible.memorisedPassages(order: sort.order)
    }

    var memorisedCount: Int { memorisedPassages(.bibleOrder).count }

    /// Practises the suggested passages in the order Memory shows, or all of them when none are.
    func startRecall() {
        startQueue(memorisedPassages(settings.memoryOrder))
    }

    /// Practises one book's suggested passages, or all of its passages when none are.
    func startBookRecall(_ bookIndex: UInt8) {
        startQueue(memorisedPassages(.bibleOrder).filter { $0.first.book == bookIndex })
    }

    /// Recalls just this passage.
    func startSingleRecall(_ passage: MemorisedPassage) {
        recall = run([passage], returnToMemory: true, single: true)
        showRecalled()
    }

    /// Practises the suggested passages in `passages`; when none are, those not snoozed; and when
    /// every one is snoozed, all of them.
    func startQueue(_ passages: [MemorisedPassage]) {
        let suggested = passages.filter(\.suggested)
        let awake = passages.filter { !$0.snoozed }
        let queue = !suggested.isEmpty ? suggested : !awake.isEmpty ? awake : passages
        guard !queue.isEmpty else {
            show("Select verses, then Memorise")
            return
        }
        recall = run(queue, returnToMemory: true, single: false)
        showRecalled()
    }

    func stopMemorising(_ passage: MemorisedPassage) {
        if study({ try bible.forget(first: passage.first) }) {
            show("Stopped memorising \(passage.reference)")
        }
    }

    /// Keeps a passage out of Suggested for a while, or until it is recalled.
    func snooze(_ passage: MemorisedPassage, for length: SnoozeLength) {
        if study({ _ = try bible.snooze(first: passage.first, days: length.rawValue) }) {
            show("Snoozed \(passage.reference) for \(length.label)")
        }
    }

    func unsnooze(_ passage: MemorisedPassage) {
        if study({ _ = try bible.unsnooze(first: passage.first) }) {
            show("Unsnoozed \(passage.reference)")
        }
    }

    /// Recalls `queue[index]`, in the translation being read, with hints as it last had them
    /// (or `settings.recallHints` before its first recall).
    private func run(
        _ queue: [MemorisedPassage], index: Int = 0, returnToMemory: Bool, single: Bool
    ) -> RecallRun {
        let passage = queue[index]
        let hints = passage.mastery == nil ? settings.recallHints : passage.defaultHints
        var run = RecallRun(queue: queue, index: index, hints: hints, returnToMemory: returnToMemory, single: single)
        // Only all of it: a grade from part of the passage would schedule the whole.
        run.whole = bible.hasPassage(translation: settings.translation, passage: run.passage)
        return run
    }

    private func showRecalled() {
        // Recalled in the translation being read.
        guard let passage = recall?.passage else { return }
        sheet = nil
        move(to: Int(passage.chapterIndex), verse: Int(passage.first.verse))
    }

    func recallChanged(_ status: RecallStatus) {
        guard var run = recall else { return }
        run.status = status
        if status.started {
            run.everStarted = true
            if run.hints { run.usedHints = true }
        }
        recall = run
    }

    /// Shows or hides first letters for this attempt. Once they show with any of it revealed,
    /// the grade counts as hinted, even if it is hidden again or they are turned off.
    func setRecallHints(_ on: Bool) {
        guard var run = recall else { return }
        run.hints = on
        if on && run.everStarted { run.usedHints = true }
        recall = run
    }

    /// Grades the passage and goes on to the next, or ends.
    func grade(_ grade: RecallGrade) {
        guard let run = recall, run.status.done else { return }
        let passage = run.passage
        var recorded = false
        // A failed save stays on the passage, to grade again.
        guard
            study({
                recorded = try bible.reviewPassage(passage: passage, grade: grade, hints: run.usedHints || run.hints)
            })
        else { return }
        guard recorded else {
            // Forgotten or replaced (by a sync, say) while it was open: not graded, and gone.
            show("\(passage.reference) changed elsewhere, so it wasn’t graded")
            var queue = run.queue
            queue.remove(at: run.index)
            next(queue, index: run.index, returnToMemory: run.returnToMemory, single: run.single)
            return
        }
        // In a queue, Again comes back at the end with hints as it now starts; a single-passage
        // recall ends on any grade, matching Mac.
        var queue = run.queue
        if grade == .again && !run.single, let again = bible.memorisedAt(verse: passage.first),
            again.isVersion(of: passage)
        {
            queue.append(again)
        }
        next(queue, index: run.index + 1, returnToMemory: run.returnToMemory, single: run.single)
    }

    /// Goes on from a passage the translation doesn't have all of, without grading it.
    func skipRecall() {
        guard let run = recall, run.status.unavailable else { return }
        var queue = run.queue
        queue.remove(at: run.index)
        next(queue, index: run.index, returnToMemory: run.returnToMemory, single: run.single)
    }

    private func next(_ queue: [MemorisedPassage], index: Int, returnToMemory: Bool, single: Bool) {
        if index < queue.count {
            recall = run(queue, index: index, returnToMemory: returnToMemory, single: single)
            showRecalled()
        } else {
            endRecall()
        }
    }

    /// Stops recalling, back to Memory if it started there.
    func endRecall() {
        let returnToMemory = recall?.returnToMemory ?? false
        recall = nil
        if returnToMemory { sheet = .memory }
    }

    // MARK: Study

    func note(_ ref: VerseRef) -> String { (try? bible.note(verse: ref)) ?? "" }

    @discardableResult
    func setNote(_ ref: VerseRef, _ body: String, over base: String) -> Bool {
        var conflict = false
        let ok = study { conflict = try bible.setNoteOver(verse: ref, body: body, base: base) }
        if ok, conflict {
            show(
                "A note was edited on two devices. Both versions are kept; you can choose on a Mac in Settings › Data."
            )
        }
        return ok
    }

    func setHighlight(_ ref: VerseRef, _ color: HighlightColor?) {
        study { try bible.setHighlight(verse: ref, color: color) }
    }

    /// Removes one of a verse's highlights (a study item's `start`), leaving its others.
    func removeHighlight(_ ref: VerseRef, _ start: UInt32) {
        study { try bible.removeHighlight(verse: ref, start: start) }
    }

    func setBookmark(_ ref: VerseRef, _ on: Bool) {
        study { try bible.setBookmark(verse: ref, on: on) }
    }

    func items(_ kind: StudyKind) -> [StudyItem] {
        bible.studyItems(kind: kind, translation: settings.translation)
    }

    func export(_ format: ExportFormat) -> String? {
        try? bible.export(format: format, translation: settings.translation)
    }

    @discardableResult
    private func study(_ change: () throws -> Void) -> Bool {
        defer { marksVersion += 1 }
        do {
            try change()
            scheduleStudyLibrarySync()
            return true
        } catch {
            show("Couldn’t save: \(error.localizedDescription)")
            return false
        }
    }

    // MARK: Toasts

    func show(_ message: String) {
        toast = message
        toastTask?.cancel()
        toastTask = Task {
            try? await Task.sleep(for: .seconds(1.6))
            guard !Task.isCancelled else { return }
            toast = nil
        }
    }

    // MARK: Saving

    private struct Saved: Codable {
        var settings: ReaderSettings?
        var chapter: Int?
        var verse: Int?
    }

    private func scheduleSave() {
        saveTask?.cancel()
        saveTask = Task {
            try? await Task.sleep(for: .seconds(1.5))
            guard !Task.isCancelled else { return }
            save()
        }
    }

    func save() {
        saveTask?.cancel()
        let saved = Saved(settings: settings, chapter: position.chapter, verse: position.verse)
        guard let data = try? JSONEncoder().encode(saved), let json = String(data: data, encoding: .utf8) else { return }
        try? bible.setSetting(key: "ios", value: json)
    }

    // MARK: Study Library (iCloud)

    func studyLibraryForeground() {
        guard settings.studyLibrary else { return }
        startStudyLibrary()
        syncStudyLibraryNow()
    }

    func syncStudyLibraryNow() {
        guard settings.studyLibrary else { return }
        studyLibraryDebounce?.cancel()
        studyLibraryRetry?.cancel()
        runStudyLibrarySync()
    }

    func chooseStudyLibraryFolder(_ url: URL) {
        Task.detached(priority: .userInitiated) { [weak self] in
            let result = Result { try StudyLibrary.choose(url) }
            await self?.applyChosenFolder(result)
        }
    }

    func useAppICloudFolder() {
        StudyLibrary.chosen = nil
        studyLibraryFolder = nil
        restartStudyLibrary()
    }

    private func applyChosenFolder(_ result: Result<StudyLibrary.ChosenFolder, Error>) {
        switch result {
        case .success(let chosen):
            StudyLibrary.chosen = chosen
            studyLibraryFolder = chosen.name
            restartStudyLibrary()
        case .failure(let error):
            show("Couldn’t use that folder: \(error.localizedDescription)")
        }
    }

    private func restartStudyLibrary() {
        guard settings.studyLibrary else {
            // Turning it on starts the first sync.
            settings.studyLibrary = true
            return
        }
        stopStudyLibrary()
        studyLibraryLabel = "Syncing…"
        studyLibraryDetail = nil
        startStudyLibrary()
        syncStudyLibraryNow()
    }

    /// UI tests never touch a real library: none, or the folder named after
    /// `--study-library-folder`.
    private static func uiTestStudyLibraryFolder() -> StudyLibrary.ChosenFolder? {
        let args = ProcessInfo.processInfo.arguments
        guard let i = args.firstIndex(of: "--study-library-folder"), i + 1 < args.count else { return nil }
        return try? StudyLibrary.choose(URL(fileURLWithPath: args[i + 1], isDirectory: true))
    }

    private func studyLibraryToggled() {
        if settings.studyLibrary {
            startStudyLibrary()
            syncStudyLibraryNow()
        } else {
            stopStudyLibrary()
            studyLibraryLabel = "Off"
            studyLibraryDetail = nil
            studyLibrarySyncing = false
        }
    }

    private func scheduleStudyLibrarySync() {
        guard settings.studyLibrary else { return }
        studyLibraryDebounce?.cancel()
        studyLibraryDebounce = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(2))
            guard !Task.isCancelled else { return }
            self?.syncStudyLibraryNow()
        }
    }

    private func startStudyLibrary() {
        guard !ProcessInfo.processInfo.arguments.contains("--uitest") else { return }
        startIdentityObserver()
        startICloudQuery()
        startStudyLibraryPoll()
    }

    private func stopStudyLibrary() {
        studyLibraryGeneration += 1
        studyLibraryDebounce?.cancel()
        studyLibraryDebounce = nil
        studyLibraryRetry?.cancel()
        studyLibraryRetry = nil
        studyLibraryPoll?.cancel()
        studyLibraryPoll = nil
        // Leave `studyLibraryTask` until that pass finishes and reports in; cancel() does not
        // stop the folder work already running, and clearing the handle here would let a new
        // pass start while the old one can still clear it.
        studyLibraryQueued = false
        queryDidGather = false
        stopICloudQuery()
        stopIdentityObserver()
    }

    private func startStudyLibraryPoll() {
        guard studyLibraryPoll == nil else { return }
        studyLibraryPoll = Task { @MainActor [weak self] in
            while let self, !Task.isCancelled, self.settings.studyLibrary {
                try? await Task.sleep(for: .seconds(30))
                guard !Task.isCancelled, self.settings.studyLibrary else { return }
                self.syncStudyLibraryNow()
            }
        }
    }

    private func startIdentityObserver() {
        guard identityObserver == nil else { return }
        identityObserver = NotificationCenter.default.addObserver(
            forName: .NSUbiquityIdentityDidChange, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.queryDidGather = false
                self?.syncStudyLibraryNow()
            }
        }
    }

    private func stopIdentityObserver() {
        if let identityObserver {
            NotificationCenter.default.removeObserver(identityObserver)
            self.identityObserver = nil
        }
    }

    private func startICloudQuery() {
        guard iCloudQuery == nil else { return }
        let query = NSMetadataQuery()
        query.predicate = NSPredicate(value: true)
        query.searchScopes = [NSMetadataQueryUbiquitousDocumentsScope]
        let center = NotificationCenter.default
        let gathered = center.addObserver(
            forName: .NSMetadataQueryDidFinishGathering, object: query, queue: .main
        ) { [weak self] note in
            Task { @MainActor [weak self] in
                self?.handleICloudQuery(note.object as? NSMetadataQuery, gathered: true)
            }
        }
        let updated = center.addObserver(
            forName: .NSMetadataQueryDidUpdate, object: query, queue: .main
        ) { [weak self] note in
            Task { @MainActor [weak self] in
                self?.handleICloudQuery(note.object as? NSMetadataQuery, gathered: false)
            }
        }
        iCloudQueryObservers = [gathered, updated]
        iCloudQuery = query
        query.start()
    }

    private func stopICloudQuery() {
        iCloudQuery?.stop()
        iCloudQuery = nil
        for observer in iCloudQueryObservers {
            NotificationCenter.default.removeObserver(observer)
        }
        iCloudQueryObservers = []
    }

    private func handleICloudQuery(_ query: NSMetadataQuery?, gathered: Bool) {
        guard let query else { return }
        query.disableUpdates()
        defer { query.enableUpdates() }
        if gathered { queryDidGather = true }
        var pending = 0
        for item in query.results {
            guard let item = item as? NSMetadataItem else { continue }
            let path = item.value(forAttribute: NSMetadataItemPathKey) as? String ?? ""
            guard path.contains(StudyLibrary.folderName) else { continue }
            let status = item.value(forAttribute: NSMetadataUbiquitousItemDownloadingStatusKey) as? String
            if status == NSMetadataUbiquitousItemDownloadingStatusNotDownloaded {
                if let url = item.value(forAttribute: NSMetadataItemURLKey) as? URL {
                    StudyLibrary.startDownloading(url)
                }
                pending += 1
            }
        }
        if pending > 0 || gathered {
            scheduleStudyLibrarySync()
        }
    }

    private func runStudyLibrarySync() {
        if studyLibraryTask != nil {
            studyLibraryQueued = true
            return
        }
        studyLibrarySyncing = true
        if studyLibraryLabel == "Off" || studyLibraryLabel.isEmpty {
            studyLibraryLabel = "Syncing…"
        }
        let bible = bible
        let queryDidGather = queryDidGather
        let generation = studyLibraryGeneration
        let chosen = StudyLibrary.chosen
        studyLibraryTask = Task.detached(priority: .utility) { [weak self] in
            let outcome = StudyLibrary.run(bible: bible, queryDidGather: queryDidGather, chosen: chosen)
            await self?.applyStudyLibrary(outcome, generation: generation)
        }
    }

    private func applyStudyLibrary(_ outcome: StudyLibrary.Outcome, generation: UInt64) {
        studyLibraryTask = nil
        if generation != studyLibraryGeneration {
            // The older pass may already have merged remote items into the local
            // store before we rejected its status. Refresh study views for those.
            if case .synced(let changed, _, _, _, _) = outcome, changed > 0 {
                marksVersion += 1
            }
            if settings.studyLibrary, studyLibraryQueued {
                studyLibraryQueued = false
                runStudyLibrarySync()
            }
            return
        }
        studyLibrarySyncing = false
        switch outcome {
        case .signedOut:
            studyLibraryLabel = "iCloud is signed out"
            studyLibraryDetail = "Sign in to iCloud in the Settings app to sync this library."
        case .unavailable:
            studyLibraryLabel = "iCloud isn’t available"
            studyLibraryDetail = "This build can’t reach its iCloud folder. Choose a folder in Files instead."
        case .waiting(let count):
            studyLibraryLabel = "Waiting for iCloud…"
            studyLibraryDetail =
                count == 1 ? "1 file is still downloading." : "\(count) files are still downloading."
            retryStudyLibrary(after: 3)
        case .waitingToAppear:
            studyLibraryLabel = "Waiting for iCloud…"
            studyLibraryDetail = "Checking for a library already in iCloud Drive."
            retryStudyLibrary(after: 3)
        case .folderMissing:
            studyLibraryLabel = "Can’t find the folder"
            studyLibraryDetail = "Choose it again, or use the app’s iCloud folder."
        case .synced(let changed, let conflicts, let label, let offline, let devices):
            let now = Date()
            lastSyncedAt = now
            studyLibraryLabel = label
            if offline {
                studyLibraryDetail = "The folder can’t be reached right now."
            } else {
                let others: String
                switch devices {
                case 0: others = "no other devices yet"
                case 1: others = "1 other device"
                default: others = "\(devices) other devices"
                }
                studyLibraryDetail = "Last synced \(now.formatted(date: .omitted, time: .shortened)) · \(others)"
            }
            if changed > 0 { marksVersion += 1 }
            if conflicts > 0 {
                show(
                    "A note was edited on two devices. Both versions are kept; you can choose on a Mac in Settings › Data."
                )
            }
        case .failed(let message):
            studyLibraryLabel = "Couldn’t sync"
            studyLibraryDetail = message
            retryStudyLibrary(after: 8)
        }
        if studyLibraryQueued {
            studyLibraryQueued = false
            runStudyLibrarySync()
        }
    }

    private func retryStudyLibrary(after seconds: Double) {
        studyLibraryRetry?.cancel()
        studyLibraryRetry = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            self?.syncStudyLibraryNow()
        }
    }
}

enum Log {
    static let app = Logger(subsystem: "dev.bible-rs.ios", category: "app")
}

/// Time since the process started, for launch measurements.
enum LaunchClock {
    static let processStart: Date = {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        guard sysctl(&mib, 4, &info, &size, nil, 0) == 0 else { return Date() }
        let t = info.kp_proc.p_starttime
        return Date(timeIntervalSince1970: Double(t.tv_sec) + Double(t.tv_usec) / 1_000_000)
    }()

    private static var logged = Set<String>()

    static func mark(_ event: String) {
        guard !logged.contains(event) else { return }
        logged.insert(event)
        let ms = Date().timeIntervalSince(processStart) * 1000
        Log.app.notice("\(event, privacy: .public): \(ms, format: .fixed(precision: 0), privacy: .public) ms after launch")
    }
}

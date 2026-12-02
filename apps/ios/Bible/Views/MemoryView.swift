import SwiftUI

/// How the Memory list is ordered.
enum MemorySort: String, Codable, CaseIterable, Identifiable {
    case priority, bibleOrder

    var id: Self { self }

    var label: String {
        switch self {
        case .priority: "Priority"
        case .bibleOrder: "Bible order"
        }
    }

    var order: MemoryOrder {
        switch self {
        case .priority: .priority
        case .bibleOrder: .bible
        }
    }

    /// Settings saved before Priority replaced Fading still open on Priority.
    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = raw == "fading" ? .priority : MemorySort(rawValue: raw) ?? .priority
    }
}

/// How long a passage can be snoozed for, in days.
enum SnoozeLength: UInt32, CaseIterable, Identifiable {
    case day = 1, threeDays = 3, week = 7, month = 30

    var id: Self { self }

    var label: String {
        switch self {
        case .day: "1 day"
        case .threeDays: "3 days"
        case .week: "1 week"
        case .month: "1 month"
        }
    }
}

extension MemoryFluency {
    var label: String {
        switch self {
        case .new: "New"
        case .effortful: "Effortful"
        case .clean: "Clean"
        case .fluent: "Fluent"
        }
    }
}

extension MemorisedPassage {
    /// "Again" after a miss, "New" before its first recall.
    var stateLabel: String? {
        if relearning { return "Again" }
        if mastery == nil { return "New" }
        return nil
    }

    /// For VoiceOver: "Suggested, Again, Effortful", "Steady, Fluent" or "Snoozed, Clean".
    var accessibilityState: String {
        var parts = [snoozed ? "Snoozed" : suggested ? "Suggested" : "Steady"]
        if relearning { parts.append("Again") }
        parts.append(fluency.label)
        return parts.joined(separator: ", ")
    }
}

/// The memorised passages, listed by reference alone so the list never gives a passage away.
/// Suggested passages stand out; the rest are quieter but can be practised any time. A passage
/// can be snoozed out of the way from its context menu or swipe actions.
struct MemoryView: View {
    @Environment(Store.self) private var store
    @Environment(\.scenePhase) private var scenePhase
    let theme: Theme
    @State private var passages: [MemorisedPassage] = []
    /// The passage whose swipe action is asking how long to snooze it.
    @State private var snoozing: MemorisedPassage?

    var body: some View {
        @Bindable var store = store
        List {
            switch store.settings.memoryOrder {
            case .priority:
                priorityList
            case .bibleOrder:
                bibleOrderList
            }
        }
        .listStyle(.plain)
        .confirmationDialog(
            "Snooze \(snoozing?.reference ?? "")",
            isPresented: Binding(get: { snoozing != nil }, set: { if !$0 { snoozing = nil } }),
            titleVisibility: .visible,
            presenting: snoozing
        ) { passage in
            ForEach(SnoozeLength.allCases) { length in
                Button(length.label) { store.snooze(passage, for: length) }
            }
            Button("Cancel", role: .cancel) {}
        }
        .overlay {
            if passages.isEmpty {
                ContentUnavailableView(
                    "Nothing memorised", systemImage: "rectangle.on.rectangle",
                    description: Text("Tap a verse, then Memorise."))
            }
        }
        .safeAreaInset(edge: .top) {
            Picker("Order", selection: $store.settings.memoryOrder) {
                ForEach(MemorySort.allCases) { sort in
                    Text(sort.label).tag(sort)
                }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, 16)
            .padding(.bottom, 8)
        }
        .safeAreaInset(edge: .bottom) {
            if !passages.isEmpty {
                practiseButton
            }
        }
        .navigationTitle("Memory")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button("Done") { store.sheet = nil }
            }
        }
        .onAppear(perform: load)
        .onChange(of: store.settings.memoryOrder) { load() }
        .onChange(of: store.marksVersion) { load() }
        .onChange(of: scenePhase) { if scenePhase == .active { load() } }
        // Passages become suggested as time passes, so what shows keeps up with what Practise picks.
        .task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(60))
                if !Task.isCancelled { load() }
            }
        }
    }

    @ViewBuilder
    private var priorityList: some View {
        let suggested = passages.filter(\.suggested)
        let steady = passages.filter { !$0.suggested && !$0.snoozed }
        let snoozed = passages.filter(\.snoozed)
        if !suggested.isEmpty {
            Section("Suggested") {
                ForEach(suggested, id: \.first) { passage in
                    row(passage, label: passage.reference)
                }
            }
        }
        if !steady.isEmpty {
            Section("Steady") {
                ForEach(steady, id: \.first) { passage in
                    row(passage, label: passage.reference)
                }
            }
        }
        if !snoozed.isEmpty {
            Section("Snoozed") {
                ForEach(snoozed, id: \.first) { passage in
                    row(passage, label: passage.reference)
                }
            }
        }
    }

    @ViewBuilder
    private var bibleOrderList: some View {
        ForEach(books, id: \.index) { book in
            Section {
                ForEach(passages.filter { $0.first.book == book.index }, id: \.first) { passage in
                    row(passage, label: passage.chapterAndVerses)
                }
            } header: {
                bookHeader(book)
            }
        }
    }

    private var books: [BookInfo] {
        store.bookList.filter { book in passages.contains { $0.first.book == book.index } }
    }

    private func bookHeader(_ book: BookInfo) -> some View {
        let inBook = passages.filter { $0.first.book == book.index }
        let anySuggested = inBook.contains(where: \.suggested)
        return HStack {
            Text(book.name)
                .accessibilityAddTraits(.isHeader)
            Spacer()
            Button {
                store.startQueue(inBook)
            } label: {
                Label(anySuggested ? "Practise" : "Practise all", systemImage: "play.fill")
                    .labelStyle(.titleAndIcon)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Color(theme.accent))
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(anySuggested ? "Practise \(book.name)" : "Practise all of \(book.name)")
            .accessibilityIdentifier("practise-\(book.name)")
        }
        .textCase(nil)
    }

    private func row(_ passage: MemorisedPassage, label: String) -> some View {
        Button {
            store.startSingleRecall(passage)
        } label: {
            HStack(spacing: 10) {
                Text(label)
                    .font(.body.weight(.semibold))
                    .foregroundStyle(Color(passage.suggested ? theme.accent : theme.ink2))
                Spacer()
                if let state = passage.stateLabel {
                    Text(state)
                        .font(.footnote)
                        .foregroundStyle(Color(passage.suggested ? theme.ink2 : theme.ink3))
                }
                MasteryRing(passage: passage, theme: theme)
            }
            .padding(.vertical, 4)
            .contentShape(Rectangle())
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(passage.reference)
        .accessibilityValue(passage.accessibilityState)
        .accessibilityHint("Recalls this passage")
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier("memory-\(passage.reference)")
        .contextMenu {
            if passage.snoozed {
                Button("Unsnooze", systemImage: "sun.max") { store.unsnooze(passage) }
            }
            Menu("Snooze", systemImage: "moon.zzz") {
                ForEach(SnoozeLength.allCases) { length in
                    Button(length.label) { store.snooze(passage, for: length) }
                }
            }
            Button("Stop Memorising", systemImage: "trash", role: .destructive) {
                store.stopMemorising(passage)
            }
        }
        .swipeActions {
            Button(role: .destructive) {
                store.stopMemorising(passage)
            } label: {
                Label("Stop Memorising", systemImage: "trash")
            }
            if passage.snoozed {
                Button {
                    store.unsnooze(passage)
                } label: {
                    Label("Unsnooze", systemImage: "sun.max")
                }
                .tint(.gray)
            } else {
                Button {
                    snoozing = passage
                } label: {
                    Label("Snooze", systemImage: "moon.zzz")
                }
                .tint(.gray)
            }
        }
    }

    private var practiseButton: some View {
        let snapshot = passages
        let anySuggested = snapshot.contains(where: \.suggested)
        return Button {
            store.startQueue(snapshot)
        } label: {
            Label(anySuggested ? "Practise" : "Practise all", systemImage: "play.fill")
                .font(.headline)
                .foregroundStyle(Color(theme.onAccent))
                .frame(maxWidth: .infinity, minHeight: 50)
                .background(Color(theme.accent), in: Capsule())
        }
        .accessibilityIdentifier("practise")
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(.bar)
    }

    private func load() {
        passages = store.memorisedPassages(store.settings.memoryOrder)
    }
}

/// How well a passage is known, as a ring that fills over about a year, coloured by how easily it
/// comes back. Dashed before its first recall.
struct MasteryRing: View {
    let passage: MemorisedPassage
    let theme: Theme

    var body: some View {
        ZStack {
            if let mastery = passage.mastery {
                Circle()
                    .stroke(Color(theme.ink3).opacity(0.24), lineWidth: 2.5)
                Circle()
                    .trim(from: 0, to: mastery)
                    .stroke(
                        Color(theme.fluencyColor(passage.fluency)),
                        style: StrokeStyle(lineWidth: 2.5, lineCap: .round))
                    .rotationEffect(.degrees(-90))
            } else {
                Circle()
                    .stroke(Color(theme.ink2), style: StrokeStyle(lineWidth: 1.5, dash: [2.5, 2.3]))
            }
        }
        .frame(width: 18, height: 18)
        // Steady rings stay quieter but keep 3:1 contrast with the paper.
        .opacity(passage.suggested ? 1 : theme.isDark ? 0.65 : 0.82)
        .accessibilityHidden(true)
    }
}

/// In Study: the way into the memorised passages.
struct MemoryRow: View {
    let theme: Theme

    var body: some View {
        NavigationLink(value: StudyDestination.memory) {
            HStack {
                Image(systemName: "rectangle.on.rectangle")
                    .foregroundStyle(Color(theme.accent))
                Text("Memory")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(Color(theme.ink))
                Spacer()
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Color(theme.ink3))
            }
            .padding(12)
            .background(Color(theme.fill), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .accessibilityIdentifier("memory")
    }
}

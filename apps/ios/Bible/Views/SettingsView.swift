import SwiftUI
import UniformTypeIdentifiers

/// Theme, type and reading options, applied as you change them.
struct SettingsView: View {
    @Environment(Store.self) private var store
    @Environment(\.dismiss) private var dismiss
    @State private var choosingFolder = false
    let theme: Theme

    var body: some View {
        @Bindable var store = store
        NavigationStack {
            Form {
                Section {
                    HStack(spacing: 12) {
                        ForEach(Appearance.allCases) { appearance in
                            ThemeSwatch(
                                appearance: appearance, selected: store.settings.appearance == appearance, accent: theme
                            ) {
                                store.settings.appearance = appearance
                            }
                        }
                    }
                    .padding(.vertical, 6)
                }

                Section("Text") {
                    HStack(spacing: 14) {
                        Image(systemName: "textformat.size.smaller")
                            .foregroundStyle(.secondary)
                        Slider(value: $store.settings.textSize, in: ReaderSettings.textSizes, step: 1)
                            .accessibilityLabel("Text size")
                            .accessibilityValue("\(Int(store.settings.textSize)) points")
                        Image(systemName: "textformat.size.larger")
                            .foregroundStyle(.secondary)
                    }
                    HStack(spacing: 14) {
                        Image(systemName: "text.alignleft")
                            .foregroundStyle(.secondary)
                        Slider(value: $store.settings.lineSpacing, in: ReaderSettings.lineSpacings, step: 0.1)
                            .accessibilityLabel("Line spacing")
                            .accessibilityValue(store.settings.lineSpacing.formatted(.number.precision(.fractionLength(1))))
                        Image(systemName: "text.justify")
                            .foregroundStyle(.secondary)
                    }
                    Text("Text follows the system’s text size too.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }

                Section("Reading") {
                    Toggle("Words of Jesus in red", isOn: $store.settings.redLetters)
                    Toggle("Verse numbers", isOn: $store.settings.verseNumbers)
                    Toggle("One verse per line", isOn: $store.settings.versePerLine)
                    Toggle("Section headings", isOn: $store.settings.headings)
                    Toggle("Search whole words only", isOn: $store.settings.wholeWords)
                }

                Section {
                    Picker("Default recall hints", selection: $store.settings.recallHints) {
                        Text("First letters").tag(true)
                        Text("No hints").tag(false)
                    }
                    .accessibilityIdentifier("settings-default-recall-hints")
                } header: {
                    Text("Memory")
                } footer: {
                    Text("New passages start with this. Once recalled, each passage remembers what you last used.")
                }

                Section {
                    NavigationLink {
                        OnlineTranslationsView()
                    } label: {
                        LabeledContent("Online Translations") {
                            let active = store.onlineTranslations.map(\.abbrev)
                            Text(active.isEmpty ? "None" : active.joined(separator: ", "))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                    .accessibilityIdentifier("online-translations-link")
                } header: {
                    Text("Translations")
                } footer: {
                    Text(
                        "Add ESV, NLT, NET, NIV (YouVersion Platform), and API.Bible translations. API keys are stored only in this device’s Keychain."
                    )
                }

                Section {
                    Toggle("Sync", isOn: $store.settings.studyLibrary)
                        .accessibilityIdentifier("study-library-icloud")
                    if store.settings.studyLibrary {
                        LabeledContent("Folder", value: store.studyLibraryFolder ?? "iCloud Drive › Bible")
                            .accessibilityIdentifier("study-library-folder")
                        Button("Choose Folder…") { choosingFolder = true }
                            .accessibilityIdentifier("study-library-choose")
                        if store.studyLibraryFolder != nil {
                            Button("Use the App’s iCloud Folder") { store.useAppICloudFolder() }
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text(store.studyLibraryLabel)
                            if let detail = store.studyLibraryDetail {
                                Text(detail)
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("study-library-status")
                        Button(store.studyLibrarySyncing ? "Syncing…" : "Sync Now") {
                            store.syncStudyLibraryNow()
                        }
                        .disabled(store.studyLibrarySyncing)
                        .accessibilityIdentifier("study-library-sync-now")
                    }
                } header: {
                    Text("Study Library (beta)")
                } footer: {
                    Text(
                        "Keep your notes, highlights, bookmarks, plans and memorised passages in a folder, and choose the same folder in the Mac app’s Settings. Off by default. Your study stays on this iPhone until you turn this on."
                    )
                }
                .fileImporter(isPresented: $choosingFolder, allowedContentTypes: [.folder]) { result in
                    if case .success(let url) = result { store.chooseStudyLibraryFolder(url) }
                }

                Section("Notes and highlights") {
                    ExportButton(title: "Export as Markdown", format: .markdown, file: "Bible notes.md")
                    ExportButton(title: "Export as JSON", format: .json, file: "Bible notes.json")
                }

                if let t = store.translation {
                    Section("About the \(t.abbrev)") {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(t.name).font(.headline)
                            if let description = t.description {
                                Text(description).font(.subheadline).foregroundStyle(.secondary)
                            }
                            Text(t.copyright.isEmpty ? t.license : t.copyright)
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 2)
                    }
                }

                Section {
                    LabeledContent("Version", value: Self.version)
                    NavigationLink("Font licences") { FontLicences() }
                }
            }
            .navigationTitle("Reading")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationBackgroundInteraction(.enabled(upThrough: .medium))
    }

    static var version: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        return "\(short) (\(build))"
    }
}

/// Manages online Bible providers and their device-local Keychain API keys.
private struct OnlineTranslationsView: View {
    @Environment(Store.self) private var store

    @State private var esvKeyDraft = ""
    @State private var nltKeyDraft = ""
    @State private var yvKeyDraft = ""
    @State private var apiBibleKeyDraft = ""

    private enum KeyField: Hashable {
        case esv, nlt, youVersion, apiBible
    }

    @FocusState private var focusedField: KeyField?

    var body: some View {
        Form {
            // MARK: ESV (Crossway)
            Section {
                statusRow("ESV API", connected: store.hasESVKey, connectedText: "Connected", idleText: "Not configured")
                    .accessibilityIdentifier("esv-status")

                SecureField(
                    store.hasESVKey ? "Paste a new key to replace" : "Paste your ESV API key",
                    text: $esvKeyDraft
                )
                .textContentType(.password)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.done)
                .focused($focusedField, equals: .esv)
                .onSubmit(saveESVKey)
                .accessibilityIdentifier("esv-api-key-field")

                if !esvKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Button(store.hasESVKey ? "Update ESV Key" : "Save ESV Key", action: saveESVKey)
                        .accessibilityIdentifier("esv-save-key")
                }

                if store.hasESVKey {
                    Button("Clear ESV Key", role: .destructive) {
                        focusedField = nil
                        esvKeyDraft = ""
                        store.clearESVAPIKey()
                    }
                    .accessibilityIdentifier("esv-clear-key")
                }

                if let url = URL(string: esvSignUpUrl()) {
                    Link(destination: url) {
                        Label("Get a Free ESV API Key", systemImage: "arrow.up.right.square")
                    }
                    .accessibilityIdentifier("esv-get-key")
                }
            } header: {
                Text("ESV (Crossway)")
            } footer: {
                Text("api.esv.org · free non-commercial key. Up to 500 verses cached.")
            }

            // MARK: NLT (Tyndale)
            Section {
                Toggle(
                    "Enable NLT",
                    isOn: Binding(
                        get: { store.hasNLT },
                        set: { store.setNLTEnabled($0) }
                    )
                )
                .accessibilityIdentifier("nlt-toggle")

                statusRow(
                    "NLT API Key",
                    connected: store.hasNLTKey,
                    connectedText: "Key saved (5,000/day)",
                    idleText: "Optional (500/day without key)"
                )
                .accessibilityIdentifier("nlt-status")

                SecureField(
                    store.hasNLTKey ? "Paste a new key to replace" : "Optional NLT API key",
                    text: $nltKeyDraft
                )
                .textContentType(.password)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.done)
                .focused($focusedField, equals: .nlt)
                .onSubmit(saveNLTKey)
                .accessibilityIdentifier("nlt-api-key-field")

                if !nltKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Button(store.hasNLTKey ? "Update NLT Key" : "Save NLT Key", action: saveNLTKey)
                        .accessibilityIdentifier("nlt-save-key")
                }

                if store.hasNLTKey {
                    Button("Clear NLT Key", role: .destructive) {
                        focusedField = nil
                        nltKeyDraft = ""
                        store.clearNLTAPIKey()
                    }
                    .accessibilityIdentifier("nlt-clear-key")
                }

                if let url = URL(string: nltSignUpUrl()) {
                    Link(destination: url) {
                        Label("Get a Free NLT API Key", systemImage: "arrow.up.right.square")
                    }
                    .accessibilityIdentifier("nlt-get-key")
                }
            } header: {
                Text("NLT (Tyndale)")
            } footer: {
                Text("api.nlt.to · works with no key (50 verses/request, 500/day), or 500 verses & 5,000/day with a free key.")
            }

            // MARK: NET Bible (bible.org)
            Section {
                Toggle(
                    "Enable NET Bible",
                    isOn: Binding(
                        get: { store.hasNET },
                        set: { store.setNETEnabled($0) }
                    )
                )
                .accessibilityIdentifier("net-toggle")
            } header: {
                Text("NET Bible (bible.org)")
            } footer: {
                Text("labs.bible.org · free, no API key needed.")
            }

            // MARK: YouVersion Platform (NIV & more)
            Section {
                statusRow(
                    "YouVersion App Key",
                    connected: store.hasYouVersionKey,
                    connectedText: "Connected",
                    idleText: "Not configured"
                )
                .accessibilityIdentifier("youversion-status")

                SecureField(
                    store.hasYouVersionKey ? "Paste a new App Key to replace" : "Paste your YouVersion App Key",
                    text: $yvKeyDraft
                )
                .textContentType(.password)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.done)
                .focused($focusedField, equals: .youVersion)
                .onSubmit(saveYouVersionKey)
                .accessibilityIdentifier("youversion-api-key-field")

                if !yvKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Button(store.hasYouVersionKey ? "Update App Key" : "Save App Key", action: saveYouVersionKey)
                        .accessibilityIdentifier("youversion-save-key")
                }

                let canBrowseYV =
                    store.hasYouVersionKey || !yvKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                NavigationLink {
                    RemoteBiblePickerView(
                        provider: .youVersion,
                        title: "YouVersion Bibles",
                        draftKey: yvKeyDraft,
                        onKeySaved: { yvKeyDraft = "" }
                    )
                } label: {
                    Label("Browse My Bibles (NIV, …)", systemImage: "books.vertical")
                }
                .disabled(!canBrowseYV)
                .accessibilityIdentifier("youversion-browse-bibles")

                let installedYV = store.installedBibles(for: .youVersion)
                ForEach(installedYV, id: \.id) { t in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(t.abbrev).font(.headline)
                            Text(t.name).font(.footnote).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button("Remove", role: .destructive) {
                            store.removeOnlineTranslation(id: t.id)
                        }
                        .font(.footnote)
                    }
                }

                if store.hasYouVersionKey {
                    Button("Clear YouVersion Key", role: .destructive) {
                        focusedField = nil
                        yvKeyDraft = ""
                        store.clearOnlineAPIKey(for: .youVersion)
                    }
                    .accessibilityIdentifier("youversion-clear-key")
                }

                if let url = URL(string: youversionSignUpUrl()) {
                    Link(destination: url) {
                        Label("Open YouVersion Platform Portal", systemImage: "arrow.up.right.square")
                    }
                    .accessibilityIdentifier("youversion-get-key")
                }
            } header: {
                Text("YouVersion Platform (NIV & more)")
            } footer: {
                Text("platform.youversion.com · accept Biblica’s Fast-Track license in your developer portal to unlock NIV (111) and other licensed Bibles.")
            }

            // MARK: API.Bible
            Section {
                statusRow(
                    "API.Bible Key",
                    connected: store.hasAPIBibleKey,
                    connectedText: "Connected",
                    idleText: "Not configured"
                )
                .accessibilityIdentifier("apibible-status")

                SecureField(
                    store.hasAPIBibleKey ? "Paste a new key to replace" : "Paste your API.Bible key",
                    text: $apiBibleKeyDraft
                )
                .textContentType(.password)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.done)
                .focused($focusedField, equals: .apiBible)
                .onSubmit(saveAPIBibleKey)
                .accessibilityIdentifier("apibible-api-key-field")

                if !apiBibleKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Button(store.hasAPIBibleKey ? "Update API.Bible Key" : "Save API.Bible Key", action: saveAPIBibleKey)
                        .accessibilityIdentifier("apibible-save-key")
                }

                let canBrowseAPI =
                    store.hasAPIBibleKey || !apiBibleKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                NavigationLink {
                    RemoteBiblePickerView(
                        provider: .apiBible,
                        title: "API.Bible Translations",
                        draftKey: apiBibleKeyDraft,
                        onKeySaved: { apiBibleKeyDraft = "" }
                    )
                } label: {
                    Label("Browse My Bibles", systemImage: "books.vertical")
                }
                .disabled(!canBrowseAPI)
                .accessibilityIdentifier("apibible-browse-bibles")

                let installedAPI = store.installedBibles(for: .apiBible)
                ForEach(installedAPI, id: \.id) { t in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(t.abbrev).font(.headline)
                            Text(t.name).font(.footnote).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button("Remove", role: .destructive) {
                            store.removeOnlineTranslation(id: t.id)
                        }
                        .font(.footnote)
                    }
                }

                if store.hasAPIBibleKey {
                    Button("Clear API.Bible Key", role: .destructive) {
                        focusedField = nil
                        apiBibleKeyDraft = ""
                        store.clearOnlineAPIKey(for: .apiBible)
                    }
                    .accessibilityIdentifier("apibible-clear-key")
                }

                if let url = URL(string: apiBibleSignUpUrl()) {
                    Link(destination: url) {
                        Label("Open API.Bible", systemImage: "arrow.up.right.square")
                    }
                    .accessibilityIdentifier("apibible-get-key")
                }
            } header: {
                Text("API.Bible")
            } footer: {
                Text("All API keys stay in this device’s Keychain (no iCloud Keychain or paid Apple Developer entitlements required).")
            }
        }
        .navigationTitle("Online Translations")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func statusRow(_ label: String, connected: Bool, connectedText: String, idleText: String) -> some View {
        LabeledContent(label) {
            HStack(spacing: 6) {
                Circle()
                    .fill(connected ? Color.green : Color.secondary.opacity(0.4))
                    .frame(width: 8, height: 8)
                Text(connected ? connectedText : idleText)
                    .foregroundStyle(connected ? .primary : .secondary)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func saveESVKey() {
        let trimmed = esvKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if store.setESVAPIKey(trimmed) {
            esvKeyDraft = ""
            focusedField = nil
        }
    }

    private func saveNLTKey() {
        let trimmed = nltKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if store.setNLTAPIKey(trimmed) {
            nltKeyDraft = ""
            focusedField = nil
        }
    }

    private func saveYouVersionKey() {
        let trimmed = yvKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if store.setOnlineAPIKey(trimmed, for: .youVersion) {
            yvKeyDraft = ""
            focusedField = nil
        }
    }

    private func saveAPIBibleKey() {
        let trimmed = apiBibleKeyDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if store.setOnlineAPIKey(trimmed, for: .apiBible) {
            apiBibleKeyDraft = ""
            focusedField = nil
        }
    }
}

/// Searchable list of Bibles licensed to a user's YouVersion Platform or API.Bible key.
private struct RemoteBiblePickerView: View {
    @Environment(Store.self) private var store
    let provider: OnlineProvider
    let title: String
    let draftKey: String
    let onKeySaved: () -> Void

    @State private var bibles: [RemoteBibleInfo] = []
    @State private var loading = false
    @State private var errorMessage: String?
    @State private var filter = ""

    private var filtered: [RemoteBibleInfo] {
        let q = filter.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return bibles }
        return bibles.filter {
            $0.abbrev.lowercased().contains(q)
                || $0.name.lowercased().contains(q)
                || $0.id.lowercased() == q
        }
    }

    var body: some View {
        Group {
            if loading && bibles.isEmpty {
                VStack(spacing: 12) {
                    ProgressView()
                    Text("Loading available Bibles…")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let errorMessage, bibles.isEmpty {
                ContentUnavailableView {
                    Label("Couldn’t Load Bibles", systemImage: "exclamationmark.triangle")
                } description: {
                    Text(errorMessage)
                } actions: {
                    Button("Try Again") {
                        Task { await load() }
                    }
                    .buttonStyle(.borderedProminent)
                }
            } else if filtered.isEmpty {
                ContentUnavailableView.search(text: filter)
            } else {
                List(filtered, id: \.id) { remote in
                    let added = store.isRemoteBibleAdded(id: remote.id, provider: provider)
                    Button {
                        store.toggleRemoteBible(remote, provider: provider)
                    } label: {
                        HStack(spacing: 12) {
                            Text(remote.abbrev)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.tint)
                                .frame(minWidth: 52, alignment: .leading)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(remote.name)
                                    .foregroundStyle(.primary)
                                if !remote.language.isEmpty {
                                    Text(remote.language)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                            }
                            Spacer()
                            Image(systemName: added ? "checkmark.circle.fill" : "plus.circle")
                                .foregroundStyle(added ? Color.accentColor : Color.secondary)
                                .imageScale(.large)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $filter, prompt: "Filter (e.g. NIV, NASB, CSB)")
        .task { await load() }
    }

    private func load() async {
        loading = true
        errorMessage = nil
        let hadDraft = !draftKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        do {
            let result = try await store.listRemoteBibles(for: provider, draftKey: draftKey)
            if hadDraft { onKeySaved() }
            bibles = result
        } catch {
            errorMessage = error.localizedDescription
        }
        loading = false
    }
}

private struct ThemeSwatch: View {
    let appearance: Appearance
    let selected: Bool
    let accent: Theme
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(spacing: 6) {
                ZStack {
                    if appearance == .system {
                        HStack(spacing: 0) {
                            Color(Theme.light.paper)
                            Color(Theme.dark.paper)
                        }
                    } else {
                        Color(Theme.named(appearance.resolved(.light)).paper)
                    }
                    Text("Aa")
                        .font(.reading(17))
                        .foregroundStyle(appearance == .system ? Color.gray : Color(Theme.named(appearance.resolved(.light)).ink))
                }
                .frame(height: 52)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(selected ? Color(accent.accent) : Color(accent.border), lineWidth: selected ? 2.5 : 1)
                }
                Text(appearance.label)
                    .font(.caption.weight(selected ? .semibold : .regular))
                    .foregroundStyle(selected ? Color(accent.accent) : .secondary)
            }
            .frame(maxWidth: .infinity)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(appearance.label) theme")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// The SIL Open Font License notices for the bundled Literata and Inter, which the licence asks
/// to travel with the fonts.
private struct FontLicences: View {
    private static let files = [("Literata", "OFL-Literata"), ("Inter", "OFL-Inter")]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                Text("Literata and Inter are bundled under the SIL Open Font License 1.1.")
                    .font(.subheadline)
                ForEach(Self.files, id: \.1) { name, file in
                    VStack(alignment: .leading, spacing: 8) {
                        Text(name).font(.headline)
                        Text(Self.text(file))
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding()
        }
        .navigationTitle("Font licences")
        .navigationBarTitleDisplayMode(.inline)
    }

    private static func text(_ file: String) -> String {
        guard let url = Bundle.main.url(forResource: file, withExtension: "txt"),
            let text = try? String(contentsOf: url, encoding: .utf8)
        else { return "SIL Open Font License 1.1: https://openfontlicense.org" }
        return text
    }
}

/// Writes the export to a file and offers it to share or save.
private struct ExportButton: View {
    @Environment(Store.self) private var store
    let title: String
    let format: ExportFormat
    let file: String
    @State private var url: URL?

    var body: some View {
        Group {
            if let url {
                ShareLink(item: url) { Label(title, systemImage: "square.and.arrow.up") }
            } else {
                Label(title, systemImage: "square.and.arrow.up").foregroundStyle(.secondary)
            }
        }
        .task {
            guard let text = store.export(format) else { return }
            let url = FileManager.default.temporaryDirectory.appendingPathComponent(file)
            if (try? text.write(to: url, atomically: true, encoding: .utf8)) != nil { self.url = url }
        }
    }
}

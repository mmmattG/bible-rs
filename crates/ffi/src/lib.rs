//! The interface the phone apps use to reach bible-core, exported with UniFFI.
//!
//! `scripts/build-ios.sh` generates Swift bindings from this crate (Kotlin would come from the
//! same place). Everything that isn't drawing happens here: a chapter arrives as blocks of styled
//! runs ([`content`]), search hits with their match ranges, and study data keyed by canonical
//! verse, so it follows the reader across translations. Calls are coarse — a chapter, a page of
//! hits — and safe from any thread.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use bible_core::books::{BIBLE_SECTIONS, BOOKS, CHAPTER_COUNT, FIRST_NT_BOOK, Testament};
use bible_core::folder::{FolderLibrary, SyncStatus};
use bible_core::library::{Chapter, Library};
use bible_core::model::{Origin, Translation};
use bible_core::online::{OnlineConfig, ProviderKind, apibible, esv, net, nlt, youversion};
use bible_core::search::{Query, Scope};
use bible_core::study::{self, StudyStore};
use bible_core::{BookId, ChapterIdx};

pub mod content;
pub mod tokens;

pub use content::{Block, BlockKind, ChapterContent, ChapterStatus, ContentOptions, Run};
pub use tokens::{Palette, ThemeName, palette};

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum BibleError {
    #[error("{message}")]
    Failed { message: String },
}

impl From<anyhow::Error> for BibleError {
    fn from(e: anyhow::Error) -> Self {
        BibleError::Failed { message: format!("{e:#}") }
    }
}

fn fail(message: impl Into<String>) -> BibleError {
    BibleError::Failed { message: message.into() }
}

/// A verse in the canonical grid: `book` 0–65 (Genesis–Revelation), `chapter` and `verse` from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct VerseRef {
    pub book: u8,
    pub chapter: u8,
    pub verse: u8,
}

impl VerseRef {
    fn core(self) -> Result<bible_core::VerseRef, BibleError> {
        let book = BookId::new(self.book as usize).ok_or_else(|| fail(format!("no book {}", self.book)))?;
        Ok(bible_core::VerseRef::new(book, self.chapter, self.verse))
    }
}

impl From<bible_core::VerseRef> for VerseRef {
    fn from(v: bible_core::VerseRef) -> Self {
        VerseRef { book: v.book.0, chapter: v.chapter, verse: v.verse }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BookInfo {
    pub index: u8,
    pub name: String,
    pub abbrev: String,
    pub chapters: u8,
    /// Index of the book's first chapter in the canonical grid.
    pub first_chapter: u16,
    pub new_testament: bool,
}

/// A run of consecutive books the book picker browses by (the Pentateuch, History, …).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BibleSection {
    pub name: String,
    /// The section's first and last books, as [`BookInfo::index`].
    pub first_book: u8,
    pub last_book: u8,
    pub new_testament: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TranslationOrigin {
    Bundled,
    Imported,
    Online,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OnlineProvider {
    Esv,
    Nlt,
    Net,
    ApiBible,
    YouVersion,
}

impl OnlineProvider {
    fn secret_name(self) -> &'static str {
        match self {
            OnlineProvider::Esv => "esv-api-key",
            OnlineProvider::Nlt => "nlt-api-key",
            OnlineProvider::Net => "net-api-key",
            OnlineProvider::ApiBible => "api-bible-key",
            OnlineProvider::YouVersion => "youversion-api-key",
        }
    }

    fn from_kind(kind: &ProviderKind) -> Self {
        match kind {
            ProviderKind::Esv => OnlineProvider::Esv,
            ProviderKind::Nlt => OnlineProvider::Nlt,
            ProviderKind::Net => OnlineProvider::Net,
            ProviderKind::ApiBible { .. } => OnlineProvider::ApiBible,
            ProviderKind::YouVersion { .. } => OnlineProvider::YouVersion,
        }
    }
}

/// A Bible available from a catalog provider (API.Bible or YouVersion Platform).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RemoteBibleInfo {
    pub id: String,
    pub abbrev: String,
    pub name: String,
    pub language: String,
    pub copyright: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TranslationInfo {
    pub id: String,
    pub abbrev: String,
    pub name: String,
    pub language: String,
    pub license: String,
    pub copyright: String,
    pub origin: TranslationOrigin,
    /// Which online provider backs this translation, if any.
    pub provider: Option<OnlineProvider>,
    /// Provider-specific Bible ID (e.g. `"111"` for YouVersion NIV, `"78a9f6124f344018-01"` for API.Bible).
    pub remote_id: Option<String>,
    /// The year of the edition a bundled text follows.
    pub year: Option<u16>,
    /// A line about a bundled text ("Red letters · modern English").
    pub description: Option<String>,
    pub red_letters: bool,
    pub headings: bool,
}

/// A reference the user typed, resolved.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Reference {
    pub book: u8,
    pub chapter: u8,
    pub chapter_index: u16,
    pub verse: Option<u8>,
    pub verse_end: Option<u8>,
    /// "John 3:16", "Psalm 23", "1 Corinthians 13:4–7".
    pub label: String,
}

impl From<bible_core::reference::Reference> for Reference {
    fn from(r: bible_core::reference::Reference) -> Self {
        Reference {
            book: r.book.0,
            chapter: r.chapter,
            chapter_index: r.chapter_idx().0,
            verse: r.verse,
            verse_end: r.verse_end,
            label: r.display(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SearchScope {
    All,
    OldTestament,
    NewTestament,
    Book { book: u8 },
}

impl From<SearchScope> for Scope {
    fn from(s: SearchScope) -> Self {
        match s {
            SearchScope::All => Scope::All,
            SearchScope::OldTestament => Scope::OldTestament,
            SearchScope::NewTestament => Scope::NewTestament,
            SearchScope::Book { book } => BookId::new(book as usize).map_or(Scope::All, Scope::Book),
        }
    }
}

/// A stretch of a string in UTF-16 code units, which is how Swift's `NSString` and Kotlin's
/// `String` count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct TextRange {
    pub start: u32,
    pub length: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchHit {
    pub verse: VerseRef,
    pub chapter_index: u16,
    /// "John 3:16", with the book named as the translation names it.
    pub reference: String,
    pub text: String,
    /// The words that matched, in `text`.
    pub matches: Vec<TextRange>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SearchPage {
    /// Verses found in all.
    pub total: u32,
    pub elapsed_ms: f64,
    /// The hits from the page's offset on.
    pub hits: Vec<SearchHit>,
    /// When nothing was found: a query with one word respelled that finds verses.
    pub suggestion: Option<SearchSuggestion>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SearchSuggestion {
    pub query: String,
    pub total: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum HighlightColor {
    Yellow,
    Green,
    Blue,
    Pink,
    Purple,
    Orange,
}

impl From<study::HighlightColor> for HighlightColor {
    fn from(c: study::HighlightColor) -> Self {
        match c {
            study::HighlightColor::Yellow => HighlightColor::Yellow,
            study::HighlightColor::Green => HighlightColor::Green,
            study::HighlightColor::Blue => HighlightColor::Blue,
            study::HighlightColor::Pink => HighlightColor::Pink,
            study::HighlightColor::Purple => HighlightColor::Purple,
            study::HighlightColor::Orange => HighlightColor::Orange,
        }
    }
}

impl From<HighlightColor> for study::HighlightColor {
    fn from(c: HighlightColor) -> Self {
        match c {
            HighlightColor::Yellow => study::HighlightColor::Yellow,
            HighlightColor::Green => study::HighlightColor::Green,
            HighlightColor::Blue => study::HighlightColor::Blue,
            HighlightColor::Pink => study::HighlightColor::Pink,
            HighlightColor::Purple => study::HighlightColor::Purple,
            HighlightColor::Orange => study::HighlightColor::Orange,
        }
    }
}

/// What the reader marks on a verse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct VerseMarks {
    pub verse: u8,
    pub highlight: Option<HighlightColor>,
    pub note: bool,
    pub bookmark: bool,
    /// The first verse in this chapter of a passage being memorised: where it starts, or the
    /// chapter's first verse for one that runs on from the chapter before.
    pub memorised: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum StudyKind {
    Bookmarks,
    Highlights,
    Notes,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StudyItem {
    pub verse: VerseRef,
    pub chapter_index: u16,
    pub reference: String,
    /// The verse in the translation asked for (empty if it hasn't the verse).
    pub text: String,
    pub highlight: Option<HighlightColor>,
    /// Which of its verse's highlights a highlight is (where it starts; 0 for a whole verse), for
    /// telling a verse's highlights apart and `remove_highlight`. 0 for notes and bookmarks.
    pub start: u32,
    /// A note's text, or a bookmark's label.
    pub body: String,
    /// Unix seconds.
    pub created: i64,
    pub updated: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ExportFormat {
    Markdown,
    /// Re-importable, by the Mac app too.
    Json,
}

/// A passage being memorised.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MemorisedPassage {
    pub first: VerseRef,
    pub last: VerseRef,
    /// The chapter of its first verse.
    pub chapter_index: u16,
    /// The chapter of its last verse: `chapter_index` unless it runs on into later chapters.
    pub last_chapter_index: u16,
    /// "John 3:16", "John 3:16–18" or "Isaiah 52:13–53:12".
    pub reference: String,
    /// The reference without the book: "3:16", "3:16–18" or "52:13–53:12".
    pub chapter_and_verses: String,
    /// The translation it is learnt in.
    pub translation: String,
    /// Unix seconds when this version was added: with its range and translation, it tells it
    /// from a replacement at the same first verse.
    pub created: i64,
    /// Tells this instance from a replacement with the same range, translation and start (added
    /// again in the same second, say). Lasts only while the app runs.
    pub version: u64,
    /// Worth recalling now: never recalled, relearning, or less than 90% likely to come back,
    /// and not snoozed.
    pub suggested: bool,
    /// Set aside for now: out of the suggestions until its snooze ends or it is recalled.
    pub snoozed: bool,
    /// Last graded Again.
    pub relearning: bool,
    /// How well it is known, from 0 to 1 (a year's stability). `None` until its first recall.
    pub mastery: Option<f64>,
    pub fluency: MemoryFluency,
    /// Whether its next recall starts with first letters as hints.
    pub default_hints: bool,
}

impl MemorisedPassage {
    fn at(m: &bible_core::memory::Memorised, now: i64) -> Self {
        MemorisedPassage {
            first: m.first.into(),
            last: m.last.into(),
            chapter_index: m.first.chapter_idx().0,
            last_chapter_index: m.last.chapter_idx().0,
            reference: m.reference(),
            chapter_and_verses: m.chapter_and_verses(),
            translation: m.translation.clone(),
            created: m.created,
            version: m.version,
            suggested: m.is_suggested(now),
            snoozed: m.is_snoozed(now),
            relearning: m.is_relearning(),
            mastery: m.progress.mastery(),
            fluency: m.progress.fluency.into(),
            default_hints: m.progress.hints,
        }
    }
}

/// How easily a passage comes back, from its recent grades and whether they had hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MemoryFluency {
    /// Never recalled.
    New,
    Effortful,
    Clean,
    Fluent,
}

impl From<bible_core::memory::Fluency> for MemoryFluency {
    fn from(f: bible_core::memory::Fluency) -> Self {
        use bible_core::memory::Fluency;
        match f {
            Fluency::New => MemoryFluency::New,
            Fluency::Effortful => MemoryFluency::Effortful,
            Fluency::Clean => MemoryFluency::Clean,
            Fluency::Fluent => MemoryFluency::Fluent,
        }
    }
}

/// How a list of memorised passages is ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MemoryOrder {
    /// Suggested first: relearning, then what a recall now would strengthen most, then never
    /// recalled. Then the rest, those most worth practising early first.
    Priority,
    /// As the Bible has them.
    Bible,
}

impl From<MemoryOrder> for bible_core::memory::MemoryOrder {
    fn from(order: MemoryOrder) -> Self {
        match order {
            MemoryOrder::Priority => bible_core::memory::MemoryOrder::Priority,
            MemoryOrder::Bible => bible_core::memory::MemoryOrder::Bible,
        }
    }
}

/// How well a passage was recalled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RecallGrade {
    Again,
    Hard,
    Good,
    Easy,
}

impl From<RecallGrade> for bible_core::memory::Grade {
    fn from(g: RecallGrade) -> Self {
        use bible_core::memory::Grade;
        match g {
            RecallGrade::Again => Grade::Again,
            RecallGrade::Hard => Grade::Hard,
            RecallGrade::Good => Grade::Good,
            RecallGrade::Easy => Grade::Easy,
        }
    }
}

/// A verse's text as typeset, with the char offsets where a new line starts inside it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecallVerse {
    pub text: String,
    pub breaks: Vec<u32>,
}

/// Where each char (Unicode scalar) of a verse appears as a recall reveals it: its place on the
/// reveal's line, or a negative number for a space; and whether it is a word's first letter.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RecallVersePlan {
    pub places: Vec<f32>,
    pub first_letters: Vec<bool>,
}

/// Chars `start..end` of verse `verse` (an index into the plan's verses).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct RecallPart {
    pub verse: u32,
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RecallPhrase {
    pub parts: Vec<RecallPart>,
    /// Where its last char is fully shown.
    pub shown: f32,
    /// Where a reveal rests after it.
    pub stop: f32,
}

/// How a recall reveals a passage (see `bible_core::memory::Reveal`): a char shows from its place
/// to `soft` units later; a reveal rests at 0, at each phrase's stop, or between words.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RecallPlan {
    pub verses: Vec<RecallVersePlan>,
    pub phrases: Vec<RecallPhrase>,
    pub word_rests: Vec<f32>,
    pub end: f32,
    pub soft: f32,
}

/// The reveal of a passage's verses, as the reader typeset them.
#[uniffi::export]
pub fn recall_plan(verses: Vec<RecallVerse>) -> RecallPlan {
    let input: Vec<(&str, Vec<usize>)> =
        verses.iter().map(|v| (v.text.as_str(), v.breaks.iter().map(|&b| b as usize).collect())).collect();
    let r = bible_core::memory::Reveal::new(&input, 5.0);
    RecallPlan {
        verses: r
            .places
            .iter()
            .zip(&r.first_letters)
            .map(|(places, firsts)| RecallVersePlan {
                places: places.iter().map(|p| p.unwrap_or(-1.0)).collect(),
                first_letters: firsts.clone(),
            })
            .collect(),
        phrases: r
            .phrases
            .iter()
            .map(|p| RecallPhrase {
                parts: p
                    .parts
                    .iter()
                    .map(|(v, range)| RecallPart {
                        verse: *v as u32,
                        start: range.start as u32,
                        end: range.end as u32,
                    })
                    .collect(),
                shown: p.shown,
                stop: p.stop,
            })
            .collect(),
        word_rests: r.word_rests().collect(),
        end: r.end,
        soft: r.soft,
    }
}

/// How a study library folder stands (see `bible_core::folder`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StudyLibraryStatus {
    /// The folder can't be reached.
    pub offline: bool,
    /// Records changed here not yet written to the folder.
    pub outgoing: u32,
    /// Files from other devices not yet read (iCloud may still be downloading them).
    pub incoming: u32,
    /// Note conflict copies waiting for the reader.
    pub conflicts: u32,
    /// Other devices writing to the folder.
    pub devices: u32,
    /// "Synced", "3 waiting", "Offline", "2 conflicts".
    pub label: String,
}

/// What one sync with a study library folder did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct StudyLibrarySync {
    /// Files read from other devices, and the records they changed here.
    pub read: u32,
    pub changed: u32,
    /// New note conflict copies.
    pub conflicts: u32,
    /// Records written for the other devices.
    pub written: u32,
    /// Files there not read yet.
    pub waiting: u32,
}

/// The translations and the study store (highlights, notes, bookmarks, settings) in one data
/// folder, laid out as the Mac app's.
#[derive(uniffi::Object)]
pub struct Bible {
    library: RwLock<Library>,
    study: Mutex<StudyStore>,
    online_updates: Arc<(Mutex<u64>, Condvar)>,
}

#[uniffi::export]
impl Bible {
    /// Opens (or creates) the data folder. Reads the translations' headers and the study store;
    /// no translation is decoded yet.
    #[uniffi::constructor]
    pub fn new(data_dir: String) -> Result<Arc<Self>, BibleError> {
        let dir = PathBuf::from(data_dir);
        let study = StudyStore::open(&dir.join("study.sqlite"))?;
        let online_updates = Arc::new((Mutex::new(0u64), Condvar::new()));
        let notify_state = online_updates.clone();
        let notify = Arc::new(move || {
            let (lock, cvar) = &*notify_state;
            let mut version = lock.lock().unwrap_or_else(|e| e.into_inner());
            *version = version.wrapping_add(1);
            cvar.notify_all();
        });
        let library = Library::open(&dir, notify);
        // Never fall back to plaintext secrets files on disk; mobile apps pass keys from their
        // own secure keychain at runtime.
        for provider in
            [OnlineProvider::Esv, OnlineProvider::Nlt, OnlineProvider::ApiBible, OnlineProvider::YouVersion]
        {
            library.set_api_key_in_memory(provider.secret_name(), "");
        }
        Ok(Arc::new(Bible { library: RwLock::new(library), study: Mutex::new(study), online_updates }))
    }

    /// Sets (or with an empty/whitespace value, clears) an online provider's API key in memory
    /// only, without touching plaintext files on disk.
    pub fn set_online_api_key(&self, provider: OnlineProvider, key: String) {
        self.library().set_api_key_in_memory(provider.secret_name(), &key);
    }

    /// Whether a non-empty API key is currently configured in memory for `provider`.
    pub fn has_online_api_key(&self, provider: OnlineProvider) -> bool {
        self.library().has_api_key_in_memory(provider.secret_name())
    }

    /// Configures the user's ESV API key in memory (never written to plaintext files on disk) and
    /// makes the ESV translation available. An empty or whitespace-only key clears it instead.
    pub fn set_esv_api_key(&self, key: String) -> Result<(), BibleError> {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return self.clear_esv_api_key();
        }
        let mut lib = self.library_mut();
        let has_esv =
            lib.entries().iter().any(|e| e.online().is_some_and(|o| o.config.provider == ProviderKind::Esv));
        if !has_esv {
            lib.add_online_in_memory(OnlineConfig {
                id: "esv".into(),
                abbrev: "ESV".into(),
                name: "English Standard Version".into(),
                provider: ProviderKind::Esv,
                copyright: esv::COPYRIGHT.into(),
            })?;
        }
        lib.set_api_key_in_memory(ProviderKind::Esv.secret_name(), trimmed);
        Ok(())
    }

    /// Clears the in-memory ESV API key, removes the ESV translation, and clears its cached text.
    pub fn clear_esv_api_key(&self) -> Result<(), BibleError> {
        self.remove_online_provider(OnlineProvider::Esv)
    }

    /// Whether an ESV API key is currently configured in memory.
    pub fn has_esv_api_key(&self) -> bool {
        self.has_online_api_key(OnlineProvider::Esv)
    }

    /// Adds the NLT (Tyndale) online translation (persisted in `online.json`, no secrets on disk).
    /// Works without a key; setting an optional `OnlineProvider::Nlt` key raises the rate limits.
    pub fn add_nlt(&self) -> Result<String, BibleError> {
        let mut lib = self.library_mut();
        if let Some(existing) =
            lib.entries().iter().find(|e| e.online().is_some_and(|o| o.config.provider == ProviderKind::Nlt))
        {
            return Ok(existing.meta.id.clone());
        }
        let id = lib.add_online(OnlineConfig {
            id: "nlt".into(),
            abbrev: "NLT".into(),
            name: "New Living Translation".into(),
            provider: ProviderKind::Nlt,
            copyright: nlt::COPYRIGHT.into(),
        })?;
        self.bump_online_version();
        Ok(id)
    }

    /// Adds the NET Bible (bible.org) online translation (no key required).
    pub fn add_net(&self) -> Result<String, BibleError> {
        let mut lib = self.library_mut();
        if let Some(existing) =
            lib.entries().iter().find(|e| e.online().is_some_and(|o| o.config.provider == ProviderKind::Net))
        {
            return Ok(existing.meta.id.clone());
        }
        let id = lib.add_online(OnlineConfig {
            id: "net".into(),
            abbrev: "NET".into(),
            name: "NET Bible".into(),
            provider: ProviderKind::Net,
            copyright: net::COPYRIGHT.into(),
        })?;
        self.bump_online_version();
        Ok(id)
    }

    /// Adds a Bible from API.Bible (persisted in `online.json`, key kept in host Keychain).
    pub fn add_api_bible(
        &self,
        bible_id: String,
        abbrev: String,
        name: String,
        copyright: String,
    ) -> Result<String, BibleError> {
        let mut lib = self.library_mut();
        let target = ProviderKind::ApiBible { bible_id: bible_id.clone() };
        if let Some(existing) =
            lib.entries().iter().find(|e| e.online().is_some_and(|o| o.config.provider == target))
        {
            return Ok(existing.meta.id.clone());
        }
        let slug = bible_core::import::slug(if abbrev.trim().is_empty() { &bible_id } else { &abbrev });
        let id = lib.add_online(OnlineConfig {
            id: format!("api-{slug}"),
            abbrev,
            name,
            provider: target,
            copyright,
        })?;
        self.bump_online_version();
        Ok(id)
    }

    /// Adds a Bible from YouVersion Platform (e.g. NIV `"111"`), persisted in `online.json`.
    pub fn add_youversion_bible(
        &self,
        bible_id: String,
        abbrev: String,
        name: String,
        copyright: String,
    ) -> Result<String, BibleError> {
        let mut lib = self.library_mut();
        let target = ProviderKind::YouVersion { bible_id: bible_id.clone() };
        if let Some(existing) =
            lib.entries().iter().find(|e| e.online().is_some_and(|o| o.config.provider == target))
        {
            return Ok(existing.meta.id.clone());
        }
        let slug = bible_core::import::slug(if abbrev.trim().is_empty() { &bible_id } else { &abbrev });
        let id = lib.add_online(OnlineConfig {
            id: format!("yv-{slug}"),
            abbrev,
            name,
            provider: target,
            copyright,
        })?;
        self.bump_online_version();
        Ok(id)
    }

    /// Removes one online translation and clears its cached text.
    pub fn remove_online_translation(&self, id: String) -> Result<(), BibleError> {
        let mut lib = self.library_mut();
        if lib.get(&id).is_none_or(|e| e.online().is_none()) {
            return Err(fail(format!("{id} is not an online translation")));
        }
        lib.remove(&id)?;
        self.bump_online_version();
        Ok(())
    }

    /// Clears the in-memory API key for `provider`, removes all translations backed by it, and
    /// clears their cached text.
    pub fn remove_online_provider(&self, provider: OnlineProvider) -> Result<(), BibleError> {
        let mut lib = self.library_mut();
        lib.set_api_key_in_memory(provider.secret_name(), "");
        let ids: Vec<String> = lib
            .entries()
            .iter()
            .filter(|e| e.online().is_some_and(|o| OnlineProvider::from_kind(&o.config.provider) == provider))
            .map(|e| e.meta.id.clone())
            .collect();
        for id in ids {
            lib.remove(&id)?;
        }
        self.bump_online_version();
        Ok(())
    }

    /// Lists Bibles accessible with an API.Bible key (blocking network call; run off main thread).
    pub fn list_api_bible_bibles(
        &self,
        key: String,
        language: Option<String>,
    ) -> Result<Vec<RemoteBibleInfo>, BibleError> {
        let base = self.library().api_bible_base.clone();
        let bibles = apibible::list_bibles(&base, key.trim(), language.as_deref())?;
        Ok(bibles
            .into_iter()
            .map(|b| RemoteBibleInfo {
                id: b.id,
                abbrev: b.abbreviation,
                name: b.name,
                language: b.language,
                copyright: String::new(),
            })
            .collect())
    }

    /// Lists Bibles accessible with a YouVersion Platform App Key (blocking network call; run off
    /// the main thread). NIV (`111`) is sorted first when present.
    pub fn list_youversion_bibles(
        &self,
        key: String,
        language: Option<String>,
    ) -> Result<Vec<RemoteBibleInfo>, BibleError> {
        let base = self.library().youversion_base.clone();
        let bibles = youversion::list_bibles(&base, key.trim(), language.as_deref())?;
        Ok(bibles
            .into_iter()
            .map(|b| RemoteBibleInfo {
                id: b.id,
                abbrev: b.abbreviation,
                name: b.name,
                language: b.language,
                copyright: b.copyright,
            })
            .collect())
    }

    /// Records that an online chapter became visible to the reader (API.Bible FUMS reporting).
    pub fn mark_chapter_displayed(&self, translation: String, index: u16) {
        let c = ChapterIdx(index.min(CHAPTER_COUNT as u16 - 1));
        if let Some(online) = self.library().get(&translation).and_then(|e| e.online()).cloned() {
            online.displayed(c);
        }
    }

    /// Attribution notice shown under chapters of an online translation (updated dynamically when
    /// the provider returns a fresh copyright notice).
    pub fn online_notice(&self, translation: String) -> Option<String> {
        self.library().get(&translation).and_then(|e| e.online()).map(|o| o.notice())
    }

    /// Clears a cached fetch failure for an online chapter so the next `chapter` call retries it.
    pub fn retry_chapter(&self, translation: String, index: u16) {
        let c = ChapterIdx(index.min(CHAPTER_COUNT as u16 - 1));
        self.library().retry_chapter(&translation, c);
    }

    /// Monotonic counter incremented whenever an online chapter finishes fetching or fails, or
    /// online translation configuration changes.
    pub fn online_version(&self) -> u64 {
        *self.online_updates.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Blocks (call off the main thread) until `online_version()` advances past `since` or
    /// `timeout_ms` elapses, returning the current version.
    pub fn wait_online_update(&self, since: u64, timeout_ms: u32) -> u64 {
        let (lock, cvar) = &*self.online_updates;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if *guard != since {
            return *guard;
        }
        let timeout = Duration::from_millis(u64::from(timeout_ms));
        let (guard, _) =
            cvar.wait_timeout_while(guard, timeout, |v| *v == since).unwrap_or_else(|e| e.into_inner());
        *guard
    }

    pub fn translations(&self) -> Vec<TranslationInfo> {
        self.library()
            .entries()
            .iter()
            .map(|e| {
                let m = &e.meta;
                let online = e.online();
                let (provider, remote_id) = match online {
                    Some(o) => {
                        let remote_id = match &o.config.provider {
                            ProviderKind::Esv => Some("ESV".into()),
                            ProviderKind::Nlt => Some("NLT".into()),
                            ProviderKind::Net => Some("NET".into()),
                            ProviderKind::ApiBible { bible_id } | ProviderKind::YouVersion { bible_id } => {
                                Some(bible_id.clone())
                            }
                        };
                        (Some(OnlineProvider::from_kind(&o.config.provider)), remote_id)
                    }
                    None => (None, None),
                };
                TranslationInfo {
                    id: m.id.clone(),
                    abbrev: m.abbrev.clone(),
                    name: m.name.clone(),
                    language: m.language.clone(),
                    license: m.license.clone(),
                    copyright: online.map_or_else(|| e.copyright(), |o| o.notice()),
                    origin: match m.origin {
                        Origin::Bundled => TranslationOrigin::Bundled,
                        Origin::Imported { .. } => TranslationOrigin::Imported,
                        Origin::Online { .. } => TranslationOrigin::Online,
                    },
                    provider,
                    remote_id,
                    year: bible_core::bundled::year(&m.id),
                    description: bible_core::bundled::description(&m.id).map(str::to_string),
                    red_letters: m.red_letters,
                    headings: m.headings,
                }
            })
            .collect()
    }

    /// Decodes a local translation now (≈20 ms for a whole Bible), so its first chapter doesn't wait.
    pub fn prepare(&self, translation: String) -> Result<(), BibleError> {
        self.library().load(&translation)?;
        Ok(())
    }

    /// Decodes translations and builds their search text on a background thread.
    pub fn warm(&self, translations: Vec<String>) {
        self.library().warm(&translations);
    }

    /// Chapter `index` (0–1188) of a translation, ready to typeset.
    pub fn chapter(&self, translation: String, index: u16, options: ContentOptions) -> ChapterContent {
        let c = ChapterIdx(index.min(CHAPTER_COUNT as u16 - 1));
        let lib = self.library();
        let meta = lib.get(&translation).map(|e| e.meta.clone());
        let status = match lib.chapter(&translation, c) {
            Chapter::Ready(t) => return content::chapter(&t, c, options),
            Chapter::Missing => ChapterStatus::Missing,
            Chapter::Pending => ChapterStatus::Pending,
            Chapter::NoKey => ChapterStatus::NoKey,
            Chapter::Failed(message) => ChapterStatus::Failed { message },
        };
        ChapterContent::unavailable(meta.as_ref(), c, status)
    }

    /// Searches a local translation: every word must appear (as a word prefix unless
    /// `whole_words`), `"quoted phrases"` in order, `-words` excluded. Returns `limit` hits from
    /// `offset` on.
    pub fn search(
        &self,
        translation: String,
        query: String,
        scope: SearchScope,
        whole_words: bool,
        offset: u32,
        limit: u32,
    ) -> Result<SearchPage, BibleError> {
        let t = self.local(&translation)?;
        let start = Instant::now();
        let q = Query::parse(&query, whole_words);
        let scope = Scope::from(scope);
        let verses = t.search_index().search(&t, &q, scope);
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let hits = verses
            .iter()
            .skip(offset as usize)
            .take(limit as usize)
            .filter_map(|&i| t.verse_view(i))
            .map(|v| {
                let text = v.plain_text();
                let r = v.reference();
                SearchHit {
                    verse: r.into(),
                    chapter_index: v.chapter.0,
                    reference: format!("{} {}:{}", t.meta.ref_name(r.book), r.chapter, r.verse),
                    matches: utf16_ranges(&text, &q.match_ranges(&text)),
                    text,
                }
            })
            .collect();
        let suggestion = (verses.is_empty() && offset == 0)
            .then(|| bible_core::search::suggest(&t, &query, scope, whole_words))
            .flatten()
            .map(|(query, total, _)| SearchSuggestion { query, total: total as u32 });
        Ok(SearchPage { total: verses.len() as u32, elapsed_ms, hits, suggestion })
    }

    /// Verses for the clipboard or a share sheet: `“text” — John 3:16 (KJV)`, or for several a
    /// reference line and numbered verses.
    pub fn copy_text(&self, translation: String, verses: Vec<VerseRef>) -> Result<String, BibleError> {
        let refs = verses.into_iter().map(VerseRef::core).collect::<Result<Vec<_>, _>>()?;
        let first = refs.first().ok_or_else(|| fail("no verses selected"))?;
        let lib = self.library();
        let t = match lib.chapter(&translation, first.chapter_idx()) {
            Chapter::Ready(t) => t,
            _ => lib.load(&translation)?,
        };
        let formatted = bible_core::copy::format_verses(&t, &refs)
            .ok_or_else(|| fail("those verses aren't in this translation"))?;
        if t.meta.abbrev.is_empty()
            && let Some(e) = lib.get(&translation)
            && !e.meta.abbrev.is_empty()
        {
            return Ok(formatted.replacen("()", &format!("({})", e.meta.abbrev), 1));
        }
        Ok(formatted)
    }

    /// Highlights, notes and bookmarks on the verses of a chapter (as numbered in `translation`).
    pub fn marks(&self, translation: String, chapter: u16) -> Vec<VerseMarks> {
        let c = ChapterIdx(chapter.min(CHAPTER_COUNT as u16 - 1));
        let numbers: Vec<u8> = match self.local(&translation) {
            Ok(t) if t.has_chapter(c) => t.verses_in(c).map(|v| v.number).collect(),
            _ => (1..=c.kjv_verses()).collect(),
        };
        let study = self.study();
        let first_number = numbers.first().copied();
        numbers
            .into_iter()
            .filter_map(|n| {
                let r = bible_core::VerseRef::new(c.book(), c.chapter(), n);
                let marks = VerseMarks {
                    verse: n,
                    highlight: study.highlight(r).map(Into::into),
                    note: study.note(r).is_some(),
                    bookmark: study.is_bookmarked(r),
                    memorised: study.memorised_at(r).is_some_and(|m| {
                        m.first == r || (m.first.chapter_idx() < c && Some(n) == first_number)
                    }),
                };
                (marks.highlight.is_some() || marks.note || marks.bookmark || marks.memorised)
                    .then_some(marks)
            })
            .collect()
    }

    /// Sets or (with `None`) clears a verse's highlight.
    pub fn set_highlight(&self, verse: VerseRef, color: Option<HighlightColor>) -> Result<(), BibleError> {
        Ok(self.study().set_highlight(verse.core()?, color.map(Into::into))?)
    }

    /// Removes one of a verse's highlights: the one a study item's `start` names.
    pub fn remove_highlight(&self, verse: VerseRef, start: u32) -> Result<(), BibleError> {
        Ok(self.study().remove_highlight(verse.core()?, start)?)
    }

    pub fn note(&self, verse: VerseRef) -> Result<Option<String>, BibleError> {
        Ok(self.study().note(verse.core()?).map(|n| n.body.clone()))
    }

    /// Saves a note; an empty one deletes it.
    pub fn set_note(&self, verse: VerseRef, body: String) -> Result<(), BibleError> {
        Ok(self.study().set_note(verse.core()?, &body)?)
    }

    /// Saves a note written over `base` (the text the editor started from). If the stored
    /// note changed meanwhile, that text is kept as a conflict copy and this returns true.
    pub fn set_note_over(&self, verse: VerseRef, body: String, base: String) -> Result<bool, BibleError> {
        Ok(self.study().set_note_over(verse.core()?, &body, &base)?)
    }

    pub fn set_bookmark(&self, verse: VerseRef, on: bool) -> Result<(), BibleError> {
        Ok(self.study().set_bookmark(verse.core()?, on.then_some(""))?)
    }

    /// Bookmarks and notes in canonical order, highlights the newest first, each with its verse's
    /// text in `translation`.
    pub fn study_items(&self, kind: StudyKind, translation: String) -> Vec<StudyItem> {
        let t = self.local(&translation).ok();
        let study = self.study();
        let text = |r| t.as_ref().and_then(|t| t.find(r)).map(|v| v.plain_text()).unwrap_or_default();
        let item = |r: bible_core::VerseRef, highlight, body: &str, created, updated| StudyItem {
            verse: r.into(),
            chapter_index: r.chapter_idx().0,
            reference: r.to_string(),
            text: text(r),
            highlight,
            start: 0,
            body: body.to_string(),
            created,
            updated,
        };
        match kind {
            StudyKind::Bookmarks => study
                .bookmarks()
                .into_iter()
                .map(|(r, b)| item(r, None, &b.label, b.created, b.created))
                .collect(),
            // Part of a verse shows the words it covers.
            StudyKind::Highlights => study
                .highlights_dated()
                .into_iter()
                .map(|(r, h)| {
                    let mut it = item(r, Some(h.color.into()), "", h.created, h.created);
                    if !h.is_whole() {
                        it.text = h.excerpt(&it.text);
                    }
                    it.start = h.start;
                    it
                })
                .collect(),
            StudyKind::Notes => study
                .notes()
                .into_iter()
                .map(|(r, n)| item(r, study.highlight(r).map(Into::into), &n.body, n.created, n.updated))
                .collect(),
        }
    }

    /// Highlights, notes and bookmarks as Markdown or (re-importable) JSON, with verse text from
    /// `translation`.
    pub fn export(&self, format: ExportFormat, translation: String) -> Result<String, BibleError> {
        let t = self.local(&translation).ok();
        let abbrev = t.as_ref().map_or_else(|| translation.clone(), |t| t.meta.abbrev.clone());
        let text = |r: bible_core::VerseRef| t.as_ref().and_then(|t| t.find(r)).map(|v| v.plain_text());
        let study = self.study();
        Ok(match format {
            ExportFormat::Markdown => study.export_markdown(&abbrev, text),
            ExportFormat::Json => study.export_json(&abbrev, text)?,
        })
    }

    /// Starts memorising verses `first..=last` of one book, perhaps across chapters, as
    /// `translation` has them.
    pub fn memorise(&self, first: VerseRef, last: VerseRef, translation: String) -> Result<(), BibleError> {
        Ok(self.study().memorise(first.core()?, last.core()?, &translation)?)
    }

    /// Stops memorising the passage that starts at `first`.
    pub fn forget(&self, first: VerseRef) -> Result<(), BibleError> {
        Ok(self.study().forget(first.core()?)?)
    }

    /// Keeps the passage that starts at `first` out of the suggestions for `days` days, or until
    /// it is recalled. Whether there was one to snooze.
    pub fn snooze(&self, first: VerseRef, days: u32) -> Result<bool, BibleError> {
        let until = study::now() + i64::from(days) * 86_400;
        Ok(self.study().snooze(first.core()?, until)?)
    }

    /// Lets the passage that starts at `first` be suggested again. Whether there was one.
    pub fn unsnooze(&self, first: VerseRef) -> Result<bool, BibleError> {
        Ok(self.study().unsnooze(first.core()?)?)
    }

    /// The passage being memorised that a verse is part of.
    pub fn memorised_at(&self, verse: VerseRef) -> Option<MemorisedPassage> {
        let v = verse.core().ok()?;
        self.study().memorised_at(v).map(|m| MemorisedPassage::at(m, study::now()))
    }

    /// Every passage being memorised, in `order`.
    pub fn memorised_passages(&self, order: MemoryOrder) -> Vec<MemorisedPassage> {
        let now = study::now();
        self.study()
            .memorised_by(order.into(), now)
            .into_iter()
            .map(|m| MemorisedPassage::at(m, now))
            .collect()
    }

    /// Whether `translation` has all of a passage, in every chapter it spans, so recalling it
    /// there tests all of it.
    pub fn has_passage(&self, translation: String, passage: MemorisedPassage) -> bool {
        let (Ok(first), Ok(last)) = (passage.first.core(), passage.last.core()) else { return false };
        if first.book != last.book || last < first {
            return false;
        }
        let library = self.library();
        first.chapter_idx().through(last.chapter_idx()).all(|c| match library.chapter(&translation, c) {
            Chapter::Ready(t) => t.has_verse_range_in(c, first, last),
            // An online chapter still on its way: the reader finds out when it arrives.
            Chapter::Pending => true,
            _ => false,
        })
    }

    /// Records a recall of the passage that starts at `first`, with first letters as hints or
    /// not, scheduling it again.
    pub fn review(&self, first: VerseRef, grade: RecallGrade, hints: bool) -> Result<(), BibleError> {
        Ok(self.study().review(first.core()?, grade.into(), hints, study::now())?)
    }

    /// Records a recall of `passage` as [`review`](Self::review) does, but only while it is still
    /// the version being memorised: one replaced or forgotten since the recall started (by a
    /// sync, say) isn't graded. Whether the recall was recorded.
    pub fn review_passage(
        &self,
        passage: MemorisedPassage,
        grade: RecallGrade,
        hints: bool,
    ) -> Result<bool, BibleError> {
        let (first, last) = (passage.first.core()?, passage.last.core()?);
        let mut study = self.study();
        let current = study.memorised_at(first).is_some_and(|m| {
            m.is_version(first, last, &passage.translation, passage.created, passage.version)
        });
        if !current {
            return Ok(false);
        }
        study.review(first, grade.into(), hints, study::now())?;
        Ok(true)
    }

    pub fn setting(&self, key: String) -> Option<String> {
        self.study().setting(&key)
    }

    pub fn set_setting(&self, key: String, value: String) -> Result<(), BibleError> {
        Ok(self.study().set_setting(&key, &value)?)
    }

    /// Syncs the study with a study library folder (one the Mac app syncs with too, through
    /// iCloud Drive, say). Blocks while it reads the folder (a file iCloud hasn't downloaded
    /// yet holds the read), so call it off the main thread; the study stays usable meanwhile.
    pub fn sync_study_library(&self, folder: String) -> Result<StudyLibrarySync, BibleError> {
        // Opening reads library.json, which may wait on the sync service: not under the lock.
        let lib = FolderLibrary::open(std::path::Path::new(&folder))?;
        let plan = lib.plan(&self.study());
        let fetched = lib.fetch(&plan)?;
        let r = lib.apply(&mut self.study(), fetched)?;
        let n = |n: usize| n.min(u32::MAX as usize) as u32;
        Ok(StudyLibrarySync {
            read: n(r.read),
            changed: n(r.merged.changed()),
            conflicts: n(r.merged.conflicts),
            written: n(r.written),
            waiting: n(r.waiting),
        })
    }

    /// How a study library folder stands, from its file names (quick).
    pub fn study_library_status(&self, folder: String) -> StudyLibraryStatus {
        // The folder is read without the study lock (it may wait on the sync service).
        let me = self.study().device_id().to_string();
        let opened = FolderLibrary::open(std::path::Path::new(&folder)).map(|lib| {
            let listing = lib.listing(&me);
            (lib, listing)
        });
        let study = self.study();
        let s = match opened {
            Ok((lib, listing)) => lib.status_of(&study, &listing),
            Err(_) => SyncStatus { offline: true, conflicts: study.conflict_count(), ..Default::default() },
        };
        let n = |n: usize| n.min(u32::MAX as usize) as u32;
        StudyLibraryStatus {
            offline: s.offline,
            outgoing: n(s.outgoing),
            incoming: n(s.incoming),
            conflicts: n(s.conflicts),
            devices: n(s.devices),
            label: s.label(),
        }
    }
}

impl Bible {
    fn library(&self) -> RwLockReadGuard<'_, Library> {
        self.library.read().unwrap_or_else(|e| e.into_inner())
    }

    fn library_mut(&self) -> RwLockWriteGuard<'_, Library> {
        self.library.write().unwrap_or_else(|e| e.into_inner())
    }

    fn study(&self) -> MutexGuard<'_, StudyStore> {
        self.study.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn local(&self, id: &str) -> Result<Arc<Translation>, BibleError> {
        Ok(self.library().load(id)?)
    }

    fn bump_online_version(&self) {
        let (lock, cvar) = &*self.online_updates;
        let mut version = lock.lock().unwrap_or_else(|e| e.into_inner());
        *version = version.wrapping_add(1);
        cvar.notify_all();
    }
}

/// Where the reader creates a free ESV API application key.
#[uniffi::export]
pub fn esv_sign_up_url() -> String {
    esv::SIGN_UP_URL.to_string()
}

/// Where the reader can request an optional free NLT API key to raise rate limits.
#[uniffi::export]
pub fn nlt_sign_up_url() -> String {
    "https://api.nlt.to".to_string()
}

/// Where the reader creates an API.Bible key.
#[uniffi::export]
pub fn api_bible_sign_up_url() -> String {
    "https://api.bible".to_string()
}

/// Where the reader creates a YouVersion Platform App Key (for NIV and other licensed Bibles).
#[uniffi::export]
pub fn youversion_sign_up_url() -> String {
    youversion::SIGN_UP_URL.to_string()
}

/// The 66 books of the canonical grid.
#[uniffi::export]
pub fn books() -> Vec<BookInfo> {
    BOOKS
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let id = BookId(i as u8);
            BookInfo {
                index: i as u8,
                name: b.name.to_string(),
                abbrev: b.abbrev.to_string(),
                chapters: b.chapters,
                first_chapter: id.first_chapter().0,
                new_testament: id >= FIRST_NT_BOOK,
            }
        })
        .collect()
}

/// The canon's eight sections in order, from the Pentateuch to the General Epistles; every book
/// is in exactly one.
#[uniffi::export]
pub fn bible_sections() -> Vec<BibleSection> {
    BIBLE_SECTIONS
        .iter()
        .map(|s| BibleSection {
            name: s.name.to_string(),
            first_book: s.first.0,
            last_book: s.last.0,
            new_testament: s.testament() == Testament::New,
        })
        .collect()
}

/// The best reading of a typed reference ("jn 3:16", "Rom 8", "1co13:4-7", "revalation 21").
#[uniffi::export]
pub fn parse_reference(input: String) -> Option<Reference> {
    bible_core::reference::parse(&input).map(Into::into)
}

/// Readings of a typed reference, the best first.
#[uniffi::export]
pub fn suggest_references(input: String, limit: u32) -> Vec<Reference> {
    bible_core::reference::suggest(&input, limit as usize).into_iter().map(Into::into).collect()
}

/// "John 3", "Psalm 23".
#[uniffi::export]
pub fn chapter_label(index: u16) -> String {
    ChapterIdx(index.min(CHAPTER_COUNT as u16 - 1)).display()
}

/// "John 3:16", "John 3:16–18", "John 3:16–4:2".
#[uniffi::export]
pub fn range_label(from: VerseRef, to: VerseRef) -> String {
    match (from.core(), to.core()) {
        (Ok(a), Ok(b)) => bible_core::reference::format_range(a.min(b), a.max(b)),
        _ => String::new(),
    }
}

fn utf16_ranges(text: &str, ranges: &[Range<usize>]) -> Vec<TextRange> {
    ranges
        .iter()
        .filter_map(|r| {
            let start = text.get(..r.start)?.encode_utf16().count();
            let length = text.get(r.clone())?.encode_utf16().count();
            Some(TextRange { start: start as u32, length: length as u32 })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    // Public-domain (KJV) wording in the ESV API JSON response format.
    const MOCK_ESV_BODY: &str = r#"{"passages":["For God So Loved the World\n\n  [16] For God so loved the world, that he gave his only begotten Son, that whosoever believeth in him should not perish, but have everlasting life.\n"]}"#;

    fn mock_esv_server(fail_first: Arc<AtomicBool>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    continue;
                }
                let mut auth = String::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.trim().split_once(':')
                        && k.eq_ignore_ascii_case("authorization")
                    {
                        auth = v.trim().to_string();
                    }
                }
                let (status, body) = if fail_first.swap(false, Ordering::SeqCst) || auth != "Token good-key" {
                    (401, "{}".to_string())
                } else {
                    (200, MOCK_ESV_BODY.to_string())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        base
    }

    #[test]
    fn online_chapter_notifies_retries_and_copies() {
        let dir = std::env::temp_dir().join(format!("bible-ffi-online-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bible = Bible::new(dir.to_string_lossy().into()).unwrap();
        let fail_first = Arc::new(AtomicBool::new(true));
        let base = mock_esv_server(fail_first);

        bible.library_mut().add_online_with_source(
            OnlineConfig {
                id: "esv".into(),
                abbrev: "ESV".into(),
                name: "English Standard Version".into(),
                provider: ProviderKind::Esv,
                copyright: esv::COPYRIGHT.into(),
            },
            Arc::new(esv::Esv::with_base(&base)),
        );
        bible.library().set_api_key_in_memory(ProviderKind::Esv.secret_name(), "good-key");

        let jn3 = parse_reference("jn 3".into()).unwrap().chapter_index;
        let v0 = bible.online_version();
        let first = bible.chapter("esv".into(), jn3, ContentOptions::default());
        assert_eq!(first.status, ChapterStatus::Pending);

        // First request fails with 401; wait_online_update wakes promptly.
        let v1 = bible.wait_online_update(v0, 5_000);
        assert_ne!(v1, v0);
        let failed = bible.chapter("esv".into(), jn3, ContentOptions::default());
        assert!(
            matches!(failed.status, ChapterStatus::Failed { ref message } if message.contains("rejected"))
        );

        // Retrying clears the failure and fetches cleanly.
        bible.retry_chapter("esv".into(), jn3);
        let v2 = bible.online_version();
        let pending = bible.chapter("esv".into(), jn3, ContentOptions::default());
        assert_eq!(pending.status, ChapterStatus::Pending);
        let v3 = bible.wait_online_update(v2, 5_000);
        assert_ne!(v3, v2);
        let ready = bible.chapter("esv".into(), jn3, ContentOptions::default());
        assert_eq!(ready.status, ChapterStatus::Ready);

        // Copy works on loaded online chapters with the (ESV) attribution.
        let copied =
            bible.copy_text("esv".into(), vec![VerseRef { book: 42, chapter: 3, verse: 16 }]).unwrap();
        assert!(copied.contains("For God so loved the world"), "{copied}");
        assert!(copied.ends_with("— John 3:16 (ESV)"), "{copied}");

        // Never wrote secrets.json.
        assert!(!dir.join("secrets.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

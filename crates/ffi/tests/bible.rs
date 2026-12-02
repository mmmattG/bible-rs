use std::path::PathBuf;
use std::sync::Arc;

use bible_ffi::*;

/// A fresh data folder per test.
fn open(name: &str) -> (Arc<Bible>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("bible-ffi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    (Bible::new(dir.to_string_lossy().into()).unwrap(), dir)
}

fn index(reference: &str) -> u16 {
    parse_reference(reference.into()).unwrap().chapter_index
}

fn text(b: &Block) -> String {
    b.runs.iter().map(|r| r.text.as_str()).collect()
}

const JOHN_3_16: VerseRef = VerseRef { book: 42, chapter: 3, verse: 16 };

#[test]
fn books_and_references() {
    let books = books();
    assert_eq!(books.len(), 66);
    assert_eq!((books[42].name.as_str(), books[42].chapters), ("John", 21));
    assert!(!books[38].new_testament && books[39].new_testament);
    assert_eq!(books[1].first_chapter, 50);

    let sections = bible_sections();
    let names: Vec<&str> = sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names[0], "Pentateuch");
    assert_eq!(names[7], "General Epistles");
    let spans: Vec<(u8, u8)> = sections.iter().map(|s| (s.first_book, s.last_book)).collect();
    assert_eq!(spans, [(0, 4), (5, 16), (17, 21), (22, 26), (27, 38), (39, 43), (44, 56), (57, 65)]);
    assert!(sections.iter().all(|s| s.new_testament == books[s.first_book as usize].new_testament));

    let r = parse_reference("jn 3:16".into()).unwrap();
    assert_eq!((r.book, r.chapter, r.verse, r.label.as_str()), (42, 3, Some(16), "John 3:16"));
    assert_eq!(chapter_label(r.chapter_index), "John 3");
    assert_eq!(parse_reference("1co13:4-7".into()).unwrap().label, "1 Corinthians 13:4–7");
    assert_eq!(parse_reference("revalation 21".into()).unwrap().label, "Revelation 21");
    assert!(parse_reference("xyzzy".into()).is_none());
    assert_eq!(suggest_references("jo 3".into(), 3)[0].label, "John 3");
    assert_eq!(range_label(VerseRef { verse: 18, ..JOHN_3_16 }, JOHN_3_16), "John 3:16–18");
}

#[test]
fn translations_list_the_bundled_texts() {
    let (bible, dir) = open("translations");
    let list = bible.translations();
    let ids: Vec<&str> = list.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["kjv", "web", "bsb", "asv", "ylt", "dby", "wbs"]);
    assert!(
        list.iter().all(|t| t.origin == TranslationOrigin::Bundled && t.license.starts_with("Public Domain"))
    );
    assert_eq!((list[0].abbrev.as_str(), list[0].year), ("KJV", Some(1769)));
    assert!(list[0].red_letters && list[2].headings);
    bible.prepare("kjv".into()).unwrap();
    assert!(bible.prepare("nlt".into()).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn prose_has_inline_numbers_and_red_letters() {
    let (bible, dir) = open("prose");
    let c = bible.chapter("kjv".into(), index("jn 3"), ContentOptions::default());
    assert_eq!(c.status, ChapterStatus::Ready);
    assert_eq!((c.book, c.chapter, c.book_name.as_str()), (42, 3, "John"));
    assert_eq!(c.book_title, "The Gospel According to St. John");
    let first = &c.blocks[0];
    assert_eq!(first.kind, BlockKind::Prose { indent: false });
    assert_eq!(first.space_before, 16.0);
    assert_eq!(first.runs[0], Run { text: "1\u{a0}".into(), verse: 1, number: true, ..plain() });
    // Later paragraphs are indented and 16 pt apart.
    assert!(
        c.blocks[1..].iter().all(|b| b.kind == BlockKind::Prose { indent: true } && b.space_before == 16.0)
    );
    let v16: Vec<&Run> = c.blocks.iter().flat_map(|b| &b.runs).filter(|r| r.verse == 16).collect();
    assert_eq!(v16[0].text, "16\u{a0}");
    assert!(v16[1].red && v16[1].text.starts_with("For God so loved the world"));
    // Translator additions are italic.
    let added: Vec<&str> =
        c.blocks.iter().flat_map(|b| &b.runs).filter(|r| r.italic).map(|r| r.text.as_str()).collect();
    assert!(added.contains(&"of") && added.contains(&"must"), "{added:?}");
    let _ = std::fs::remove_dir_all(dir);
}

fn plain() -> Run {
    Run {
        text: String::new(),
        verse: 0,
        number: false,
        red: false,
        italic: false,
        bold: false,
        small_caps: false,
        offset: 0,
        added: false,
    }
}

#[test]
fn psalms_hang_numbers_and_set_lord_in_small_caps() {
    let (bible, dir) = open("psalm");
    let c = bible.chapter("kjv".into(), index("ps 23"), ContentOptions::default());
    assert_eq!(c.blocks[0].kind, BlockKind::PsalmTitle);
    assert_eq!((text(&c.blocks[0]).as_str(), c.blocks[0].space_before), ("A Psalm of David.", 0.0));
    let line = &c.blocks[1];
    assert_eq!((line.kind, line.space_before), (BlockKind::Poetry { level: 1 }, 16.0));
    assert_eq!((line.gutter.as_deref(), line.gutter_verse), (Some("1"), 1));
    assert!(line.runs.iter().all(|r| !r.number));
    assert_eq!(text(line), "The LORD is my shepherd; I shall not want.");
    let lord: Vec<(&str, bool)> = line.runs.iter().take(2).map(|r| (r.text.as_str(), r.small_caps)).collect();
    assert_eq!(lord, [("The L", false), ("ORD", true)]);

    // The BSB opens a psalm with a heading over its title; second lines are indented a level.
    let c = bible.chapter("bsb".into(), index("ps 3"), ContentOptions::default());
    let kinds: Vec<BlockKind> = c.blocks.iter().take(5).map(|b| b.kind).collect();
    assert_eq!(
        kinds,
        [
            BlockKind::PsalmHeading,
            BlockKind::PsalmTitle,
            BlockKind::Poetry { level: 1 },
            BlockKind::Poetry { level: 2 },
            BlockKind::Poetry { level: 1 },
        ]
    );
    assert_eq!(c.blocks[3].gutter, None);
    assert!(c.blocks.iter().any(|b| b.kind == BlockKind::Right && text(b) == "Selah"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn headings_numbers_and_verse_per_line_follow_the_options() {
    let (bible, dir) = open("options");
    let gen1 = index("gen 1");
    let c = bible.chapter("bsb".into(), gen1, ContentOptions::default());
    assert_eq!(c.blocks[0].kind, BlockKind::Heading { level: 1 });
    assert_eq!((text(&c.blocks[0]).as_str(), c.blocks[0].space_before), ("The Creation", 24.0));
    // The paragraph after a heading: the heading's 8 pt plus the paragraph gap, and no indent.
    assert_eq!((c.blocks[1].kind, c.blocks[1].space_before), (BlockKind::Prose { indent: false }, 24.0));

    let bare = bible.chapter("bsb".into(), gen1, ContentOptions { headings: false, ..Default::default() });
    assert!(bare.blocks.iter().all(|b| !matches!(b.kind, BlockKind::Heading { .. })));
    assert_eq!(bare.blocks[0].space_before, 16.0);

    let per_line = ContentOptions { verse_per_line: true, ..Default::default() };
    let c = bible.chapter("web".into(), index("jn 3"), per_line);
    assert_eq!(c.blocks.len(), 36);
    for (i, b) in c.blocks.iter().enumerate() {
        assert_eq!(b.gutter.as_deref(), Some((i + 1).to_string().as_str()));
        assert_eq!(b.space_before, if i == 0 { 16.0 } else { 8.0 });
    }

    let no_numbers = ContentOptions { verse_numbers: false, ..per_line };
    let c = bible.chapter("web".into(), index("jn 3"), no_numbers);
    assert!(c.blocks.iter().all(|b| b.gutter.is_none() && b.runs.iter().all(|r| !r.number)));
    let _ = std::fs::remove_dir_all(dir);
}

/// Every verse's words arrive, in order, in runs marked with its number.
#[test]
fn every_chapter_keeps_all_its_text() {
    let (bible, dir) = open("complete");
    let squash =
        |s: &str| s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect::<String>();
    for id in ["kjv", "bsb"] {
        let t = bible_core::bundled::load(id).unwrap();
        for c in bible_core::ChapterIdx::all() {
            for options in
                [ContentOptions::default(), ContentOptions { verse_per_line: true, ..Default::default() }]
            {
                let content = bible.chapter(id.into(), c.0, options);
                for v in t.verses_in(c) {
                    let got: String = content
                        .blocks
                        .iter()
                        .flat_map(|b| &b.runs)
                        .filter(|r| r.verse == v.number && !r.number)
                        .map(|r| r.text.as_str())
                        .collect();
                    assert_eq!(squash(&got), squash(&v.plain_text()), "{id} {}:{}", c.display(), v.number);
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn search_pages_and_utf16_match_ranges() {
    let (bible, dir) = open("search");
    let page = bible.search("kjv".into(), "love one another".into(), SearchScope::All, false, 0, 5).unwrap();
    assert!(page.total > 5 && page.hits.len() == 5, "{}", page.total);
    assert!(page.elapsed_ms < 1_000.0);
    let rest = bible
        .search("kjv".into(), "love one another".into(), SearchScope::All, false, page.total - 2, 5)
        .unwrap();
    assert_eq!(rest.hits.len(), 2);

    // The WEB's curly quotes are three bytes in UTF-8 and one unit in UTF-16.
    let john = SearchScope::Book { book: 42 };
    let page = bible.search("web".into(), "kingdom".into(), john, false, 0, 100).unwrap();
    let hit = page.hits.iter().find(|h| h.reference == "John 3:3").unwrap();
    assert!(hit.text.contains('“'));
    let units: Vec<u16> = hit.text.encode_utf16().collect();
    let m = hit.matches[0];
    let matched = String::from_utf16(&units[m.start as usize..(m.start + m.length) as usize]).unwrap();
    assert_eq!(matched, "Kingdom");
    assert_eq!((hit.verse, hit.chapter_index), (VerseRef { book: 42, chapter: 3, verse: 3 }, index("jn 3")));

    let nt = bible.search("kjv".into(), "faith".into(), SearchScope::NewTestament, false, 0, 1).unwrap();
    let ot = bible.search("kjv".into(), "faith".into(), SearchScope::OldTestament, false, 0, 1).unwrap();
    assert!(nt.total > ot.total && nt.hits[0].verse.book >= 39);
    assert!(bible.search("nlt".into(), "love".into(), SearchScope::All, false, 0, 1).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_search_that_finds_nothing_suggests_a_spelling() {
    let (bible, dir) = open("suggest");
    let page = bible.search("kjv".into(), "bethsaida pool".into(), SearchScope::All, true, 0, 10).unwrap();
    assert_eq!(page.total, 0);
    let s = page.suggestion.unwrap();
    assert_eq!((s.query.as_str(), s.total), ("bethesda pool", 1));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn study_marks_follow_the_verse_and_persist() {
    let (bible, dir) = open("study");
    let jn3 = index("jn 3");
    assert!(bible.marks("kjv".into(), jn3).is_empty());
    bible.set_highlight(JOHN_3_16, Some(HighlightColor::Green)).unwrap();
    bible.set_note(JOHN_3_16, "God's love".into()).unwrap();
    bible.set_bookmark(VerseRef { verse: 1, ..JOHN_3_16 }, true).unwrap();
    bible.set_setting("ios".into(), "{\"theme\":\"sepia\"}".into()).unwrap();
    assert!(bible.set_highlight(VerseRef { book: 66, ..JOHN_3_16 }, None).is_err());
    drop(bible);

    let bible = Bible::new(dir.to_string_lossy().into()).unwrap();
    let marks = bible.marks("web".into(), jn3);
    assert_eq!(
        marks,
        [
            VerseMarks { verse: 1, highlight: None, note: false, bookmark: true, memorised: false },
            VerseMarks {
                verse: 16,
                highlight: Some(HighlightColor::Green),
                note: true,
                bookmark: false,
                memorised: false
            },
        ]
    );
    assert_eq!(bible.note(JOHN_3_16).unwrap().as_deref(), Some("God's love"));
    assert_eq!(bible.setting("ios".into()).as_deref(), Some("{\"theme\":\"sepia\"}"));

    let notes = bible.study_items(StudyKind::Notes, "web".into());
    assert_eq!((notes[0].reference.as_str(), notes[0].body.as_str()), ("John 3:16", "God's love"));
    assert!(notes[0].text.starts_with("For God so loved the world"));
    assert_eq!(notes[0].highlight, Some(HighlightColor::Green));
    assert_eq!(bible.study_items(StudyKind::Bookmarks, "kjv".into())[0].verse.verse, 1);
    assert_eq!(bible.study_items(StudyKind::Highlights, "kjv".into())[0].chapter_index, jn3);

    let md = bible.export(ExportFormat::Markdown, "kjv".into()).unwrap();
    assert!(md.contains("### John 3:16") && md.contains("God's love"), "{md}");
    assert!(bible.export(ExportFormat::Json, "kjv".into()).unwrap().contains("\"color\": \"green\""));

    bible.set_note(JOHN_3_16, "  ".into()).unwrap();
    bible.set_highlight(JOHN_3_16, None).unwrap();
    bible.set_bookmark(VerseRef { verse: 1, ..JOHN_3_16 }, false).unwrap();
    assert!(bible.marks("kjv".into(), jn3).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn copy_text_carries_the_reference() {
    let (bible, dir) = open("copy");
    let one = bible.copy_text("kjv".into(), vec![JOHN_3_16]).unwrap();
    assert!(one.starts_with("“For God so loved the world") && one.ends_with("” — John 3:16 (KJV)"), "{one}");
    let two = bible.copy_text("web".into(), vec![JOHN_3_16, VerseRef { verse: 17, ..JOHN_3_16 }]).unwrap();
    assert!(two.starts_with("John 3:16–17 (WEB)\n16 For God so loved"), "{two}");
    assert!(bible.copy_text("kjv".into(), vec![VerseRef { verse: 99, ..JOHN_3_16 }]).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn unknown_translations_and_chapters_fail_softly() {
    let (bible, dir) = open("missing");
    let c = bible.chapter("nlt".into(), index("jn 3"), ContentOptions::default());
    assert!(matches!(c.status, ChapterStatus::Failed { .. }) && c.blocks.is_empty());
    assert_eq!(c.book_name, "John");
    let last = bible.chapter("kjv".into(), u16::MAX, ContentOptions::default());
    assert_eq!((last.book, last.chapter), (65, 22));
    let _ = std::fs::remove_dir_all(dir);
}

/// Highlights of parts of a verse (made on the Mac or the web, or imported) list one row each on
/// the phone, told apart by where they start, and one can be removed alone.
#[test]
fn a_verse_with_several_highlights_lists_each() {
    let dir = std::env::temp_dir().join(format!("bible-ffi-parts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        use bible_core::study::{HighlightColor as Colour, StudyStore, TextSpan};
        let kjv = bible_core::bundled::load("kjv").unwrap();
        let v = bible_core::VerseRef::new(bible_core::BookId(42), 3, 16);
        let text = |r: bible_core::VerseRef| kjv.find(r).map(|v| v.text.to_string());
        let mut s = StudyStore::open(&dir.join("study.sqlite")).unwrap();
        s.highlight_span(&TextSpan { first: v, start: 4, last: v, end: 26 }, Some(Colour::Yellow), text)
            .unwrap();
        s.highlight_span(&TextSpan { first: v, start: 96, last: v, end: 113 }, Some(Colour::Green), text)
            .unwrap();
    }
    let bible = Bible::new(dir.to_string_lossy().into()).unwrap();
    let items = bible.study_items(StudyKind::Highlights, "kjv".into());
    let rows: Vec<(u32, &str)> = items.iter().map(|i| (i.start, i.text.as_str())).collect();
    assert_eq!(rows.len(), 2);
    assert!(rows.contains(&(4, "…God so loved the world…")), "{rows:?}");
    assert!(rows.contains(&(96, "…should not perish…")), "{rows:?}");
    bible.remove_highlight(JOHN_3_16, 96).unwrap();
    let left = bible.study_items(StudyKind::Highlights, "kjv".into());
    assert_eq!((left.len(), left[0].start, left[0].highlight), (1, 4, Some(HighlightColor::Yellow)));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn memorising_and_recall_plans() {
    let (bible, dir) = open("memory");
    let v17 = VerseRef { verse: 17, ..JOHN_3_16 };
    bible.memorise(JOHN_3_16, v17, "kjv".into()).unwrap();
    let m = bible.memorised_at(v17).unwrap();
    assert_eq!(
        (m.reference.as_str(), m.translation.as_str(), m.chapter_index),
        ("John 3:16–17", "kjv", index("jn 3"))
    );
    assert_eq!((m.mastery, m.fluency, m.suggested, m.default_hints), (None, MemoryFluency::New, true, true));
    let marks = bible.marks("kjv".into(), index("jn 3"));
    assert!(marks.iter().any(|m| m.verse == 16 && m.memorised), "the passage's first verse is marked");
    assert!(!marks.iter().any(|m| m.verse == 17 && m.memorised));
    bible.review(JOHN_3_16, RecallGrade::Good, true).unwrap();
    for order in [MemoryOrder::Priority, MemoryOrder::Bible] {
        let passages = bible.memorised_passages(order);
        assert_eq!(passages.len(), 1);
        let m = &passages[0];
        assert!(m.mastery.is_some_and(|x| x > 0.0 && x < 1.0), "just recalled: {m:?}");
        assert_eq!((m.suggested, m.relearning, m.fluency), (false, false, MemoryFluency::Effortful));
        assert!(m.default_hints, "hints until a recall goes without them");
    }
    let hinted = bible.memorised_at(JOHN_3_16).unwrap().mastery.unwrap();
    bible.review(JOHN_3_16, RecallGrade::Good, false).unwrap();
    let m = bible.memorised_at(JOHN_3_16).unwrap();
    assert!(m.mastery.unwrap() >= hinted, "letting go of hints doesn't empty the ring");
    assert!(!m.default_hints, "the next recall goes without hints too");
    bible.review(JOHN_3_16, RecallGrade::Again, false).unwrap();
    let m = bible.memorised_at(JOHN_3_16).unwrap();
    assert!(m.suggested && m.relearning, "Again stays suggested: {m:?}");
    assert!(m.mastery.unwrap() >= 0.08, "a sliver still shows");
    assert_eq!(m.fluency, MemoryFluency::Effortful);
    bible.forget(JOHN_3_16).unwrap();
    assert!(bible.memorised_at(JOHN_3_16).is_none());

    // The WEB leaves out Luke 17:36, so recalling Luke 17:35–36 there would test only half of it.
    let luke = VerseRef { book: 41, chapter: 17, verse: 35 };
    bible.memorise(luke, VerseRef { verse: 36, ..luke }, "kjv".into()).unwrap();
    let m = bible.memorised_at(luke).unwrap();
    assert!(bible.has_passage("kjv".into(), m.clone()));
    assert!(!bible.has_passage("web".into(), m));

    let text = "I have hidden Your word in my heartthat I might not sin against You.";
    let at = text.find("that").unwrap() as u32;
    let plan = recall_plan(vec![RecallVerse { text: text.into(), breaks: vec![at] }]);
    assert_eq!(plan.phrases.len(), 2);
    assert_eq!(plan.phrases[0].parts, [RecallPart { verse: 0, start: 0, end: at }]);
    assert_eq!(plan.verses[0].places.len(), text.chars().count());
    assert!(plan.verses[0].places[1] < 0.0, "a space has no place");
    assert!(plan.verses[0].first_letters[at as usize]);
    assert_eq!(plan.end, plan.phrases[1].stop);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn memorising_a_passage_across_chapters() {
    let (bible, dir) = open("memory-chapters");
    let isaiah = |chapter, verse| VerseRef { book: 22, chapter, verse };
    bible.memorise(isaiah(52, 13), isaiah(53, 12), "kjv".into()).unwrap();
    let m = bible.memorised_at(isaiah(53, 5)).unwrap();
    assert_eq!(
        (m.reference.as_str(), m.chapter_and_verses.as_str(), m.chapter_index, m.last_chapter_index),
        ("Isaiah 52:13–53:12", "52:13–53:12", index("isa 52"), index("isa 53"))
    );
    let memorised = |chapter| {
        bible
            .marks("kjv".into(), index(chapter))
            .into_iter()
            .filter(|m| m.memorised)
            .map(|m| m.verse)
            .collect::<Vec<_>>()
    };
    assert_eq!(memorised("isa 52"), [13], "where it starts");
    assert_eq!(memorised("isa 53"), [1], "and where it runs on into the next chapter");
    assert!(memorised("isa 54").is_empty());
    assert!(bible.has_passage("kjv".into(), m.clone()));
    assert!(bible.has_passage("web".into(), m.clone()));
    assert!(bible.review_passage(m, RecallGrade::Good, false).unwrap());
    assert!(bible.memorised_at(isaiah(52, 13)).unwrap().mastery.is_some());

    // Memorising part of it in its second chapter replaces it.
    bible.memorise(isaiah(53, 1), isaiah(53, 5), "kjv".into()).unwrap();
    let passages = bible.memorised_passages(MemoryOrder::Bible);
    assert_eq!(passages.iter().map(|m| m.reference.as_str()).collect::<Vec<_>>(), ["Isaiah 53:1–5"]);
    assert_eq!(passages[0].last_chapter_index, passages[0].chapter_index);
    assert!(memorised("isa 52").is_empty());
    assert!(
        bible.memorise(isaiah(53, 1), VerseRef { book: 23, chapter: 1, verse: 1 }, "kjv".into()).is_err()
    );

    // The WEB leaves out Luke 17:36, so Luke 17:35–18:2 isn't all there, but 17:37–18:2 is.
    let luke = |chapter, verse| VerseRef { book: 41, chapter, verse };
    bible.memorise(luke(17, 35), luke(18, 2), "kjv".into()).unwrap();
    let m = bible.memorised_at(luke(18, 1)).unwrap();
    assert!(bible.has_passage("kjv".into(), m.clone()));
    assert!(!bible.has_passage("web".into(), m));
    bible.memorise(luke(17, 37), luke(18, 2), "kjv".into()).unwrap();
    assert!(bible.has_passage("web".into(), bible.memorised_at(luke(18, 1)).unwrap()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_snoozed_passage_leaves_the_suggestions_until_unsnoozed_or_recalled() {
    let (bible, dir) = open("memory-snooze");
    let v18 = VerseRef { verse: 18, ..JOHN_3_16 };
    bible.memorise(JOHN_3_16, JOHN_3_16, "kjv".into()).unwrap();
    bible.memorise(v18, v18, "kjv".into()).unwrap();
    let m = bible.memorised_at(JOHN_3_16).unwrap();
    assert!(m.suggested && !m.snoozed);

    assert!(bible.snooze(JOHN_3_16, 7).unwrap());
    assert!(!bible.snooze(VerseRef { verse: 17, ..JOHN_3_16 }, 7).unwrap(), "nothing starts there");
    let m = bible.memorised_at(JOHN_3_16).unwrap();
    assert!(!m.suggested && m.snoozed);
    let order = bible.memorised_passages(MemoryOrder::Priority);
    assert_eq!(order.iter().map(|m| m.first.verse).collect::<Vec<_>>(), [18, 16], "snoozed last");

    assert!(bible.unsnooze(JOHN_3_16).unwrap());
    assert!(bible.memorised_at(JOHN_3_16).unwrap().suggested);

    bible.snooze(JOHN_3_16, 1).unwrap();
    let m = bible.memorised_at(JOHN_3_16).unwrap();
    assert!(bible.review_passage(m, RecallGrade::Again, false).unwrap());
    let m = bible.memorised_at(JOHN_3_16).unwrap();
    assert!(!m.snoozed && m.suggested, "a recall ends the snooze");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_recall_of_a_replaced_passage_is_not_graded() {
    let (bible, dir) = open("memory-version");
    let v17 = VerseRef { verse: 17, ..JOHN_3_16 };
    bible.memorise(JOHN_3_16, v17, "kjv".into()).unwrap();
    let recalled = bible.memorised_at(JOHN_3_16).unwrap();
    assert!(recalled.created > 0);
    assert!(bible.review_passage(recalled.clone(), RecallGrade::Good, false).unwrap());
    assert!(bible.memorised_at(JOHN_3_16).unwrap().mastery.is_some());

    // Replaced while the recall was open (a sync, say): its grade doesn't go to the new one.
    bible.memorise(JOHN_3_16, JOHN_3_16, "kjv".into()).unwrap();
    assert!(!bible.review_passage(recalled.clone(), RecallGrade::Again, false).unwrap());
    let replacement = bible.memorised_at(JOHN_3_16).unwrap();
    assert_eq!((replacement.mastery, replacement.relearning), (None, false));
    assert!(bible.review_passage(replacement.clone(), RecallGrade::Good, false).unwrap());

    bible.forget(JOHN_3_16).unwrap();
    assert!(!bible.review_passage(replacement, RecallGrade::Good, false).unwrap());

    // Added again at once, the same range and translation in the same second: still a new one.
    bible.memorise(JOHN_3_16, JOHN_3_16, "kjv".into()).unwrap();
    let recalled = bible.memorised_at(JOHN_3_16).unwrap();
    bible.forget(JOHN_3_16).unwrap();
    bible.memorise(JOHN_3_16, JOHN_3_16, "kjv".into()).unwrap();
    let again = bible.memorised_at(JOHN_3_16).unwrap();
    assert_ne!(again.version, recalled.version);
    assert!(!bible.review_passage(recalled, RecallGrade::Again, false).unwrap());
    assert!(!bible.memorised_at(JOHN_3_16).unwrap().relearning);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]

fn a_study_library_folder_carries_notes_between_devices() {
    let (phone, a) = open("library-phone");
    let (mac, b) = open("library-mac");
    let folder = std::env::temp_dir().join(format!("bible-ffi-library-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path: String = folder.to_string_lossy().into();

    phone.set_note(JOHN_3_16, "For God so loved".into()).unwrap();
    assert_eq!(phone.study_library_status(path.clone()).label, "1 waiting");
    let r = phone.sync_study_library(path.clone()).unwrap();
    assert_eq!((r.read, r.written), (0, 1));
    let r = mac.sync_study_library(path.clone()).unwrap();
    assert_eq!((r.read, r.changed, r.conflicts), (1, 1, 0));
    assert_eq!(mac.note(JOHN_3_16).unwrap().as_deref(), Some("For God so loved"));
    let s = mac.study_library_status(path.clone());
    assert_eq!((s.label.as_str(), s.devices), ("Synced", 1));

    let gone: String = folder.join("not-there").to_string_lossy().into();
    assert!(mac.study_library_status(gone.clone()).offline);
    assert!(mac.sync_study_library(gone).is_err());
    for d in [a, b, folder] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_study_library_folder_carries_memorised_passages_between_devices() {
    let (phone, a) = open("library-phone-memory");
    let (mac, b) = open("library-mac-memory");
    let folder = std::env::temp_dir().join(format!("bible-ffi-library-memory-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path: String = folder.to_string_lossy().into();

    let v17 = VerseRef { verse: 17, ..JOHN_3_16 };
    phone.memorise(JOHN_3_16, v17, "kjv".into()).unwrap();
    let r = phone.sync_study_library(path.clone()).unwrap();
    assert_eq!((r.read, r.written), (0, 1));
    let r = mac.sync_study_library(path.clone()).unwrap();
    assert_eq!((r.read, r.changed, r.conflicts), (1, 1, 0));
    let m = mac.memorised_at(JOHN_3_16).unwrap();
    assert_eq!((m.reference.as_str(), m.translation.as_str()), ("John 3:16–17", "kjv"));

    phone.review(JOHN_3_16, RecallGrade::Good, false).unwrap();
    let r = phone.sync_study_library(path.clone()).unwrap();
    assert_eq!((r.read, r.written), (0, 2));
    let r = mac.sync_study_library(path.clone()).unwrap();
    assert_eq!((r.read, r.changed), (1, 2));
    let passages = mac.memorised_passages(MemoryOrder::Priority);
    assert_eq!(passages.len(), 1);
    assert!(passages[0].mastery.is_some(), "the phone's recall came across");
    assert!(!passages[0].default_hints, "and that it went without hints");
    assert_eq!(passages[0].fluency, MemoryFluency::Clean);

    phone.forget(JOHN_3_16).unwrap();
    let r = phone.sync_study_library(path.clone()).unwrap();
    assert_eq!((r.read, r.written), (0, 2));
    mac.sync_study_library(path.clone()).unwrap();
    assert!(mac.memorised_at(JOHN_3_16).is_none());

    let isaiah = |chapter, verse| VerseRef { book: 22, chapter, verse };
    phone.memorise(isaiah(52, 13), isaiah(53, 12), "kjv".into()).unwrap();
    phone.sync_study_library(path.clone()).unwrap();
    mac.sync_study_library(path.clone()).unwrap();
    let m = mac.memorised_at(isaiah(53, 12)).unwrap();
    assert_eq!((m.reference.as_str(), m.last_chapter_index), ("Isaiah 52:13–53:12", index("isa 53")));

    for d in [a, b, folder] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn saving_a_note_over_a_changed_base_keeps_a_conflict_copy() {
    let (bible, dir) = open("note-over");
    bible.set_note(JOHN_3_16, "first".into()).unwrap();
    bible.set_note(JOHN_3_16, "remote".into()).unwrap();
    assert!(bible.set_note_over(JOHN_3_16, "typed here".into(), "first".into()).unwrap());
    assert_eq!(bible.note(JOHN_3_16).unwrap().as_deref(), Some("typed here"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn esv_key_configures_in_memory_without_persisting_secrets() {
    let (bible, dir) = open("esv-key");
    assert!(!bible.has_esv_api_key());
    assert!(!bible.translations().iter().any(|t| t.id == "esv"));
    assert_eq!(esv_sign_up_url(), "https://api.esv.org/account/create-application/");

    let v0 = bible.online_version();
    bible.set_esv_api_key("  test-token-123  ".into()).unwrap();
    assert!(bible.has_esv_api_key());
    assert!(bible.online_version() > v0);
    let esv = bible.translations().into_iter().find(|t| t.id == "esv").expect("ESV added");
    assert_eq!(esv.abbrev, "ESV");
    assert_eq!(esv.origin, TranslationOrigin::Online);
    assert!(esv.copyright.contains("Crossway"));

    // Neither a plaintext secrets file nor online.json is written on disk.
    assert!(!dir.join("secrets.json").exists());
    assert!(!dir.join("online.json").exists());

    // Updating the key keeps a single ESV entry.
    let v1 = bible.online_version();
    bible.set_esv_api_key("test-token-456".into()).unwrap();
    assert_eq!(bible.translations().iter().filter(|t| t.id == "esv").count(), 1);
    assert!(bible.online_version() > v1);

    // Reopening without supplying a key from the host keychain does not expose ESV.
    let reopened = Bible::new(dir.to_string_lossy().into()).unwrap();
    assert!(!reopened.has_esv_api_key());
    assert!(!reopened.translations().iter().any(|t| t.id == "esv"));
    drop(reopened);

    // Clearing removes ESV and clears the in-memory key.
    let v2 = bible.online_version();
    bible.clear_esv_api_key().unwrap();
    assert!(!bible.has_esv_api_key());
    assert!(!bible.translations().iter().any(|t| t.id == "esv"));
    assert!(bible.online_version() > v2);

    // Setting whitespace-only clears too.
    bible.set_esv_api_key("test-token-789".into()).unwrap();
    assert!(bible.has_esv_api_key());
    bible.set_esv_api_key("   ".into()).unwrap();
    assert!(!bible.has_esv_api_key());
    assert!(!bible.translations().iter().any(|t| t.id == "esv"));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn online_providers_nlt_net_apibible_youversion_never_persist_secrets() {
    let (bible, dir) = open("online-all");
    assert_eq!(nlt_sign_up_url(), "https://api.nlt.to");
    assert_eq!(api_bible_sign_up_url(), "https://api.bible");
    assert_eq!(youversion_sign_up_url(), "https://platform.youversion.com");

    // NLT and NET can be added with no API keys; NLT also accepts an optional key in memory.
    let nlt_id = bible.add_nlt().unwrap();
    assert_eq!(nlt_id, "nlt");
    assert_eq!(bible.add_nlt().unwrap(), "nlt"); // idempotent
    let net_id = bible.add_net().unwrap();
    assert_eq!(net_id, "net");

    bible.set_online_api_key(OnlineProvider::Nlt, "  nlt-key-1  ".into());
    assert!(bible.has_online_api_key(OnlineProvider::Nlt));

    // YouVersion Platform (e.g. NIV 111) and API.Bible store keys in memory only while persisting
    // non-secret translation entries in online.json.
    bible.set_online_api_key(OnlineProvider::YouVersion, "yv-key-1".into());
    let niv_id = bible
        .add_youversion_bible(
            "111".into(),
            "NIV".into(),
            "New International Version".into(),
            "Test NIV notice".into(),
        )
        .unwrap();
    assert_eq!(niv_id, "yv-niv");

    bible.set_online_api_key(OnlineProvider::ApiBible, "ab-key-1".into());
    let csb_id = bible
        .add_api_bible("csb-01".into(), "CSB".into(), "Christian Standard Bible".into(), String::new())
        .unwrap();
    assert_eq!(csb_id, "api-csb");

    let all = bible.translations();
    let niv = all.iter().find(|t| t.id == "yv-niv").expect("NIV added");
    assert_eq!(niv.provider, Some(OnlineProvider::YouVersion));
    assert_eq!(niv.remote_id.as_deref(), Some("111"));
    assert_eq!(niv.copyright, "Test NIV notice");

    let csb = all.iter().find(|t| t.id == "api-csb").expect("CSB added");
    assert_eq!(csb.provider, Some(OnlineProvider::ApiBible));
    assert_eq!(csb.remote_id.as_deref(), Some("csb-01"));
    assert!(csb.copyright.contains("API.Bible"));

    // Plaintext secrets.json is never created; online.json contains no keys.
    assert!(!dir.join("secrets.json").exists());
    let online_json = std::fs::read_to_string(dir.join("online.json")).unwrap();
    assert!(!online_json.contains("nlt-key-1"));
    assert!(!online_json.contains("yv-key-1"));
    assert!(!online_json.contains("ab-key-1"));

    // Reopening preserves the non-secret online selections while keys start empty until hydrated
    // from the host keychain.
    let reopened = Bible::new(dir.to_string_lossy().into()).unwrap();
    assert!(!reopened.has_online_api_key(OnlineProvider::Nlt));
    assert!(!reopened.has_online_api_key(OnlineProvider::YouVersion));
    assert!(!reopened.has_online_api_key(OnlineProvider::ApiBible));
    assert!(reopened.translations().iter().any(|t| t.id == "yv-niv"));
    assert!(reopened.translations().iter().any(|t| t.id == "nlt"));
    assert!(reopened.translations().iter().any(|t| t.id == "net"));
    drop(reopened);

    // Removing a single translation or an entire provider cleans up properly.
    bible.remove_online_translation("net".into()).unwrap();
    assert!(!bible.translations().iter().any(|t| t.id == "net"));
    assert!(bible.remove_online_translation("kjv".into()).is_err());

    bible.remove_online_provider(OnlineProvider::YouVersion).unwrap();
    assert!(!bible.has_online_api_key(OnlineProvider::YouVersion));
    assert!(!bible.translations().iter().any(|t| t.id == "yv-niv"));

    let _ = std::fs::remove_dir_all(dir);
}

//! Memorising and recalling in the running app: a recall hides a memorised verse in place, a click
//! reveals a word and a drag across the reader the rest, and Return grades it Good, scheduling it
//! days on; M memorises the selected verse, and the verse menu stops it. The sidebar's Memory row
//! opens the Memory page: suggested passages lead, a row recalls just its passage and returns, and
//! Practise recalls the suggested ones in turn (or one book's, in Bible order). Each passage keeps
//! its own hints. A passage the translation doesn't have all of is skipped, parallel columns wait,
//! and Back returns to the page and reading place the recall began from. A passage can run on into
//! the next chapter: selected, memorised, marked, listed and recalled as one.
//! Its own test binary because it sets `BIBLE_RS_OFFSCREEN` (see `book_picker_app.rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bible_core::books::{BookId, ChapterIdx, VerseRef};
use bible_core::memory::Grade;
use bible_core::memory::interval_label;
use bible_rs::app::{BibleApp, History, Startup, initialize, online_counter};
use bible_rs::pages::Page;
use bible_rs::reader::TextPos;
use bible_rs::theme;
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const JOHN: BookId = BookId(42);

fn press(h: &mut Harness<'_, BibleApp>, pos: Pos2, pressed: bool) {
    h.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    h.step();
}

fn drag(h: &mut Harness<'_, BibleApp>, from: Pos2, to: Pos2) {
    h.event(Event::PointerMoved(from));
    h.step();
    press(h, from, true);
    for i in 1..=8 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 8.0)));
        h.step();
    }
    press(h, to, false);
    // The reveal springs to rest.
    h.run_steps(90);
}

fn click(h: &mut Harness<'_, BibleApp>, at: Pos2) {
    h.event(Event::PointerMoved(at));
    h.step();
    press(h, at, true);
    press(h, at, false);
    h.run_steps(2);
}

/// A trackpad scroll moving the content by `delta` points.
fn wheel(h: &mut Harness<'_, BibleApp>, delta: egui::Vec2) {
    h.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    });
    h.step();
}

/// Where the app draws `label`, if it does.
fn text_at(h: &Harness<'_, BibleApp>, label: &str) -> Option<Pos2> {
    fn find(shape: &egui::Shape, label: &str) -> Option<Pos2> {
        match shape {
            egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, label)),
            egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect().center()),
            _ => None,
        }
    }
    h.output().shapes.iter().find_map(|s| find(&s.shape, label))
}

/// Every text the app draws, and where.
fn texts(h: &Harness<'_, BibleApp>) -> Vec<(String, Pos2)> {
    fn collect(shape: &egui::Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            egui::Shape::Text(t) => {
                out.push((t.galley.text().to_string(), t.visual_bounding_rect().center()))
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    h.output().shapes.iter().for_each(|s| collect(&s.shape, &mut out));
    out
}

/// Whether the app draws a count like "1 of 2", or a grade with when it brings a passage back.
fn shows_counts(h: &Harness<'_, BibleApp>) -> bool {
    let numeric = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    texts(h).iter().any(|(t, _)| {
        t.contains(" · ") || t.split_once(" of ").is_some_and(|(a, b)| numeric(a) && numeric(b))
    })
}

/// How strongly the words `needle` show (0 hidden, 1 full ink), at their most visible glyph.
fn ink(h: &Harness<'_, BibleApp>, needle: &str) -> f32 {
    fn find(shape: &egui::Shape, needle: &str) -> Option<f32> {
        match shape {
            egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, needle)),
            egui::Shape::Text(t) => {
                let text = t.galley.text();
                let start = text[..text.find(needle)?].chars().count();
                let chars = start..start + needle.chars().count();
                let mut base = 0;
                let mut most = 0.0f32;
                for placed in &t.galley.rows {
                    for (i, glyph) in placed.row.glyphs.iter().enumerate() {
                        if !chars.contains(&(base + i)) || !glyph.chr.is_alphanumeric() {
                            continue;
                        }
                        let first = glyph.first_vertex as usize;
                        for v in &placed.row.visuals.mesh.vertices[first..first + 4] {
                            let c = if v.color == egui::Color32::PLACEHOLDER {
                                t.fallback_color
                            } else {
                                v.color
                            };
                            most = most.max(c.a() as f32 / 255.0 * t.opacity_factor);
                        }
                    }
                    base += placed.row.glyphs.len() + usize::from(placed.ends_with_newline);
                }
                Some(most)
            }
            _ => None,
        }
    }
    h.output()
        .shapes
        .iter()
        .find_map(|s| find(&s.shape, needle))
        .unwrap_or_else(|| panic!("{needle} on screen"))
}

fn key(h: &mut Harness<'_, BibleApp>, key: Key) {
    h.key_press(key);
    h.run_steps(2);
}

/// Clicks `label` on the open page.
fn click_text(h: &mut Harness<'_, BibleApp>, label: &str) {
    let at = text_at(h, label).unwrap_or_else(|| panic!("{label} on screen"));
    click(h, at);
    h.run_steps(30);
}

/// Opens the Memory page from the sidebar's row, which shows no count.
fn open_memory(h: &mut Harness<'_, BibleApp>) {
    h.state_mut().settings.sidebar_open = true;
    h.run_steps(30);
    let row = text_at(h, "Memory").expect("the sidebar's Memory row");
    let sidebar = row.x..bible_rs::theme::metrics::SIDEBAR_WIDTH;
    let badge = texts(h).into_iter().any(|(t, at)| {
        (at.y - row.y).abs() < 4.0 && sidebar.contains(&at.x) && t.chars().all(|c| c.is_ascii_digit())
    });
    assert!(!badge, "the Memory row has no count");
    click(h, row);
    h.state_mut().settings.sidebar_open = false;
    h.run_steps(30);
    assert_eq!(h.state().pages.page, Page::Memory);
}

/// Reveals all of the passage being recalled.
fn reveal(h: &mut Harness<'_, BibleApp>) {
    let middle = Pos2::new(300.0, 450.0);
    drag(h, middle, middle + vec2(1000.0, 0.0));
    assert!(h.state().reader.recall.as_ref().expect("recalling").done());
}

/// Opens the context menu at `at` with a right-click.
fn right_click(h: &mut Harness<'_, BibleApp>, at: Pos2) {
    h.event(Event::PointerMoved(at));
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.step();
    }
    h.run_steps(10);
}

fn recalling(h: &Harness<'_, BibleApp>) -> Option<VerseRef> {
    h.state().reader.recall.as_ref().map(|r| r.passage.first)
}

#[test]
fn a_memorised_verse_is_recalled_in_place() {
    // SAFETY: the only test in this binary, so nothing else reads the environment meanwhile.
    unsafe {
        std::env::set_var("BIBLE_RS_OFFSCREEN", "1");
        std::env::set_var("BIBLE_RS_BACKGROUND", "1");
        std::env::set_var("BIBLE_RS_DEMO", "memorise:jn 3:16;recall");
    }
    let dir = std::env::temp_dir().join(format!("bible-rs-recall-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut init = initialize(dir.clone(), Arc::new(|| {})).expect("loading data");
    init.settings.onboarded = true;
    init.settings.translation = "kjv".into();
    let c = ChapterIdx::new(JOHN, 3).unwrap();
    init.settings.chapter = c.0;
    let startup =
        Startup { t0: Instant::now(), probe: false, init: Duration::ZERO, first_ui: None, frames: 0 };
    let mut h = Harness::builder().with_size(egui::vec2(1280.0, 800.0)).build_eframe(|cc| {
        cc.egui_ctx.set_fonts(theme::font_definitions());
        BibleApp::new(cc, init, online_counter(), startup)
    });
    h.run_steps(4);
    h.state_mut().reader.jump(c, Some(16), false);
    h.run_steps(6);
    let v16 = VerseRef::new(JOHN, 3, 16);

    // The demo steps memorise John 3:16 and start recalling what is due: it, hidden in place.
    h.run_steps(10);
    let recall = h.state().reader.recall.as_ref().expect("recalling");
    assert_eq!(recall.passage.first, v16);
    assert!(!recall.started() && !recall.done());

    // A drag across the reader reveals all of it, wherever it starts.
    let text = bible_core::bundled::load("kjv").unwrap().find(v16).unwrap().text.to_string();
    let at = |h: &Harness<'_, BibleApp>, offset: usize| {
        h.state().reader.point_at(TextPos { verse: v16, offset, column: 0 }).expect("on screen")
    };
    let start = at(&h, 0);

    // A two-finger swipe to the left shows more, and its drift up or down doesn't scroll the page.
    let anchor = h.state().reader.anchor;
    h.event(Event::PointerMoved(start));
    for _ in 0..6 {
        wheel(&mut h, vec2(-40.0, 6.0));
    }
    let recall = h.state().reader.recall.as_ref().unwrap();
    assert!(recall.started(), "a swipe left reveals");
    assert_eq!(h.state().reader.anchor, anchor, "the page holds still while swiping");
    // Once the swipe has settled, scrolling up or down moves the page again.
    h.run_steps(40);
    for _ in 0..4 {
        wheel(&mut h, vec2(0.0, -40.0));
    }
    h.run_steps(20);
    assert_ne!(h.state().reader.anchor, anchor, "a vertical scroll still scrolls");
    h.state_mut().reader.recall.as_mut().unwrap().reset();
    h.run_steps(90);
    assert!(!h.state().reader.recall.as_ref().unwrap().started());
    // A click shows a word.
    h.state_mut().reader.jump(c, Some(16), false);
    h.run_steps(6);
    let p = at(&h, text.find("God").unwrap());
    click(&mut h, p);
    h.run_steps(90);
    let recall = h.state().reader.recall.as_ref().unwrap();
    assert!(recall.started() && !recall.done(), "one click shows one word");
    // A drag reveals wherever it starts in the reader.
    let middle = Pos2::new(300.0, 450.0);
    drag(&mut h, middle, middle + vec2(1000.0, 0.0));
    assert!(h.state().reader.recall.as_ref().unwrap().done(), "a long drag shows the whole passage");
    // Another translation's words start the passage over, so it can't be graded on the old reveal.
    h.state_mut().settings.translation = "bsb".into();
    h.run_steps(20);
    let recall = h.state().reader.recall.as_ref().unwrap();
    assert!(!recall.started() && !recall.done(), "switching translation starts over");
    drag(&mut h, middle, middle + vec2(1000.0, 0.0));
    assert!(h.state().reader.recall.as_ref().unwrap().done());

    // A new passage starts with first letters as hints; the bar shows no count, and once all of it
    // shows, the four grades without when each brings it back.
    let recall = h.state().reader.recall.as_ref().unwrap();
    assert!(recall.letters && recall.used_hints(), "a new passage starts with hints");
    assert!(!shows_counts(&h));
    for grade in ["Again", "Hard", "Good", "Easy"] {
        assert!(text_at(&h, grade).is_some(), "{grade} once all of it shows");
    }

    // Return grades it Good, with the hints it showed, and goes back to where you were reading.
    key(&mut h, Key::Enter);
    h.run_steps(30);
    assert!(h.state().reader.recall.is_none(), "the only passage suggested is done");
    assert_eq!(h.state().pages.page, Page::Reader);
    assert_eq!(h.state().reader.location, (c, 1), "where the demo was reading");
    let m = h.state().study.memorised_at(v16).unwrap().clone();
    assert_eq!(m.schedule.reps, 1);
    assert_eq!(interval_label(bible_core::study::now(), m.schedule.due), "2 days");
    assert!(h.state().study.reviews(v16)[0].hints);
    assert!(!m.is_suggested(bible_core::study::now()), "it is steady now");

    // M memorises the selected verse. Pressing it again, or on part of a passage, never resets it.
    let v17 = VerseRef::new(JOHN, 3, 17);
    h.state_mut().reader.jump(c, Some(16), false);
    h.run_steps(10);
    h.state_mut().reader.set_selection(Some(v17));
    key(&mut h, Key::M);
    let m = h.state().study.memorised_at(v17).cloned().expect("memorised");
    assert_eq!(m.translation, "bsb");
    h.state_mut().study.review(v17, Grade::Good, true, bible_core::study::now()).unwrap();
    key(&mut h, Key::M);
    assert_eq!(h.state().study.reviews(v17).len(), 1, "a stray M keeps the passage and its recalls");

    // Stopping is the verse menu's Stop Memorising.
    let p = h.state().reader.point_at(TextPos { verse: v17, offset: 0, column: 0 }).expect("on screen");
    h.event(Event::PointerMoved(p));
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos: p,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.step();
    }
    h.run_steps(10);
    let stop = text_at(&h, "Stop Memorising").expect("the verse menu offers Stop Memorising");
    click(&mut h, stop);
    assert!(h.state().study.memorised_at(v17).is_none());

    // The sidebar's Memory row opens the Memory page. Suggested passages (new ones here) lead,
    // with John 3:16 steady after them, by reference only.
    let psalm = VerseRef::new(BookId::PSALMS, 23, 1);
    h.state_mut().study.memorise(v17, v17, "kjv").unwrap();
    h.state_mut().study.memorise(psalm, psalm, "kjv").unwrap();
    open_memory(&mut h);
    let y = |h: &Harness<'_, BibleApp>, label: &str| text_at(h, label).unwrap_or_else(|| panic!("{label}")).y;
    assert!(y(&h, "SUGGESTED") < y(&h, "Psalm 23:1"));
    assert!(y(&h, "Psalm 23:1") < y(&h, "John 3:17"));
    assert!(y(&h, "John 3:17") < y(&h, "STEADY"));
    assert!(y(&h, "STEADY") < y(&h, "John 3:16"));
    assert!(text_at(&h, "New").is_some() && text_at(&h, "Practise").is_some());
    assert!(!shows_counts(&h));

    // A row recalls just its passage; a grade, even Again, returns to the page.
    click_text(&mut h, "John 3:16");
    assert_eq!(recalling(&h), Some(v16));
    assert_eq!(h.state().pages.page, Page::Reader);
    reveal(&mut h);
    key(&mut h, Key::Num1);
    assert_eq!(recalling(&h), None, "one passage, even after Again");
    assert_eq!(h.state().pages.page, Page::Memory);
    assert!(text_at(&h, "STEADY").is_none(), "Again makes it suggested");
    assert!(y(&h, "John 3:16") < y(&h, "Psalm 23:1"), "relearning first");
    assert!(text_at(&h, "Again").is_some());
    // Esc returns to the page too, without grading.
    click_text(&mut h, "John 3:17");
    assert_eq!(recalling(&h), Some(v17));
    key(&mut h, Key::Escape);
    assert_eq!((recalling(&h), h.state().pages.page), (None, Page::Memory));
    assert!(h.state().study.reviews(v17).is_empty());
    // So does the toolbar's Back, even with no reading history to go back through.
    click_text(&mut h, "John 3:17");
    h.state_mut().history = History::default();
    h.run_steps(4);
    h.get_by_label("Back").click();
    h.run_steps(10);
    assert_eq!((recalling(&h), h.state().pages.page), (None, Page::Memory));
    // A passage replaced since its recall began (from another translation, here) keeps none of
    // that recall's grade.
    click_text(&mut h, "John 3:17");
    reveal(&mut h);
    h.state_mut().study.forget(v17).unwrap();
    h.state_mut().study.memorise(v17, v17, "web").unwrap();
    key(&mut h, Key::Enter);
    assert_eq!((recalling(&h), h.state().pages.page), (None, Page::Memory));
    assert!(h.state().study.reviews(v17).is_empty(), "the replacement starts fresh");
    assert_eq!(h.state().study.memorised_at(v17).unwrap().translation, "web");
    // The toolbar field filters by reference, and is still there on coming back.
    h.state_mut().pages.query = "john".into();
    h.run_steps(4);
    assert!(text_at(&h, "Psalm 23:1").is_none() && text_at(&h, "John 3:17").is_some());
    click_text(&mut h, "John 3:17");
    key(&mut h, Key::Escape);
    assert_eq!(h.state().pages.query, "john");
    h.state_mut().pages.query.clear();
    h.run_steps(4);

    // Each passage keeps its own hints. Turned off before anything shows, the recall counts as
    // without hints, and the passage starts that way next time.
    click_text(&mut h, "John 3:16");
    assert!(h.state().reader.recall.as_ref().unwrap().letters, "its last recall had hints");
    click_text(&mut h, "Hints: first letters");
    let recall = h.state().reader.recall.as_ref().unwrap();
    assert!(!recall.letters && !recall.used_hints());
    reveal(&mut h);
    key(&mut h, Key::Enter);
    assert!(!h.state().study.reviews(v16).last().unwrap().hints);
    click_text(&mut h, "John 3:16");
    assert!(!h.state().reader.recall.as_ref().unwrap().letters, "no hints, as last time");
    // Turned on partway, the recall counts as with hints, even if turned off again.
    key(&mut h, Key::ArrowRight);
    h.run_steps(60);
    click_text(&mut h, "Hints: none");
    click_text(&mut h, "Hints: first letters");
    let recall = h.state().reader.recall.as_ref().unwrap();
    assert!(!recall.letters && recall.used_hints());
    reveal(&mut h);
    key(&mut h, Key::Enter);
    assert!(h.state().study.reviews(v16).last().unwrap().hints);
    assert_eq!(h.state().pages.page, Page::Memory);
    // Hints that showed once words did still count after hiding them all again, so turning hints
    // off then isn't starting without them.
    click_text(&mut h, "John 3:16");
    key(&mut h, Key::ArrowRight);
    h.run_steps(60);
    key(&mut h, Key::ArrowLeft);
    h.run_steps(60);
    assert!(!h.state().reader.recall.as_ref().unwrap().started());
    click_text(&mut h, "Hints: first letters");
    reveal(&mut h);
    key(&mut h, Key::Enter);
    assert!(h.state().study.reviews(v16).last().unwrap().hints, "hidden again, still hinted");
    // Likewise after another translation starts the passage over.
    click_text(&mut h, "John 3:16");
    key(&mut h, Key::ArrowRight);
    h.run_steps(60);
    h.state_mut().settings.translation = "kjv".into();
    h.run_steps(20);
    assert!(!h.state().reader.recall.as_ref().unwrap().started());
    click_text(&mut h, "Hints: first letters");
    reveal(&mut h);
    key(&mut h, Key::Enter);
    assert!(h.state().study.reviews(v16).last().unwrap().hints, "started over, still hinted");
    h.state_mut().settings.translation = "bsb".into();
    h.run_steps(10);

    // Practise recalls only the suggested passages, in turn, with no count; Again comes back at
    // the end, and the last grade returns to the page.
    click_text(&mut h, "Practise");
    assert_eq!(recalling(&h), Some(psalm));
    assert!(!shows_counts(&h));
    reveal(&mut h);
    key(&mut h, Key::Num1);
    assert_eq!(recalling(&h), Some(v17), "on to the next");
    reveal(&mut h);
    key(&mut h, Key::Enter);
    assert_eq!(recalling(&h), Some(psalm), "Again comes back");
    reveal(&mut h);
    key(&mut h, Key::Enter);
    assert_eq!((recalling(&h), h.state().pages.page), (None, Page::Memory));
    assert_eq!(h.state().study.reviews(v16).len(), 6, "steady John 3:16 waits");
    assert!(text_at(&h, "Practise all").is_some(), "nothing is suggested now");

    // In Bible order, passages group by book, each with its own Practise: John's recalls only its
    // suggested John 1:1, and the Psalms', with none suggested, says Practise all.
    let john1 = VerseRef::new(JOHN, 1, 1);
    h.state_mut().study.memorise(john1, john1, "kjv").unwrap();
    h.run_steps(4);
    click_text(&mut h, "Bible order");
    assert!(y(&h, "23:1") < y(&h, "1:1"));
    assert!(y(&h, "1:1") < y(&h, "3:16") && y(&h, "3:16") < y(&h, "3:17"));
    // The button heading the book whose first row is `first_row`.
    let book_practise = |h: &Harness<'_, BibleApp>, label: &str, first_row: &str| {
        let row = y(h, first_row);
        texts(h)
            .into_iter()
            .filter(|(t, at)| t == label && at.y < row)
            .max_by(|a, b| a.1.y.total_cmp(&b.1.y))
            .unwrap_or_else(|| panic!("{label} heading {first_row}"))
            .1
    };
    // With the toolbar field showing only John 3, John's button practises just what shows: none of
    // it is suggested, so all of it.
    h.state_mut().pages.query = "john 3".into();
    h.run_steps(4);
    assert!(text_at(&h, "1:1").is_none());
    let at = book_practise(&h, "Practise all", "3:16");
    click(&mut h, at);
    h.run_steps(30);
    for v in [v16, v17] {
        assert_eq!(recalling(&h), Some(v));
        reveal(&mut h);
        key(&mut h, Key::Enter);
    }
    assert_eq!((recalling(&h), h.state().pages.page), (None, Page::Memory), "not John 1:1");
    h.state_mut().pages.query.clear();
    h.run_steps(4);
    let at = book_practise(&h, "Practise", "1:1");
    click(&mut h, at);
    h.run_steps(30);
    assert_eq!(recalling(&h), Some(john1));
    reveal(&mut h);
    key(&mut h, Key::Enter);
    assert_eq!((recalling(&h), h.state().pages.page), (None, Page::Memory), "only John 1:1");
    let at = book_practise(&h, "Practise all", "23:1");
    click(&mut h, at);
    h.run_steps(30);
    assert_eq!(recalling(&h), Some(psalm));
    key(&mut h, Key::Escape);
    assert_eq!(h.state().pages.page, Page::Memory);

    // Practising from the Memory page while reading Genesis 1 in the WEB, beside a parallel
    // column. Luke 17:35–36 is memorised from the KJV, but the WEB leaves out verse 36; Romans
    // 8:38–39 is suggested after it.
    click_text(&mut h, "Priority");
    let luke = VerseRef::new(BookId(41), 17, 35);
    let romans = VerseRef::new(BookId(44), 8, 38);
    h.state_mut().study.memorise(luke, VerseRef::new(BookId(41), 17, 36), "kjv").unwrap();
    h.state_mut().study.memorise(romans, VerseRef::new(BookId(44), 8, 39), "kjv").unwrap();
    h.state_mut().settings.translation = "web".into();
    h.state_mut().settings.parallel_on = true;
    h.state_mut().pages.open(Page::Reader);
    let genesis = ChapterIdx::new(BookId(0), 1).unwrap();
    h.state_mut().reader.jump(genesis, Some(1), false);
    h.run_steps(20);
    assert_eq!(h.state().columns().len(), 2);
    open_memory(&mut h);
    click_text(&mut h, "Practise");
    assert_eq!(h.state().columns().len(), 1, "one column, so another translation can't give it away");

    // Part of Luke 17:35–36 can't be graded for all of it; Return skips it and the session goes on.
    let recall = h.state().reader.recall.as_ref().expect("recalling");
    assert_eq!(recall.passage.first, luke);
    assert!(recall.unavailable() && !recall.done());
    assert!(text_at(&h, "Not all of it is in this translation").is_some());
    key(&mut h, Key::Enter);
    let recall = h.state().reader.recall.as_ref().expect("the rest of the session");
    assert_eq!(recall.passage.first, romans);
    assert!(!recall.unavailable());
    assert!(h.state().study.reviews(luke).is_empty(), "skipped, not graded");
    assert!(h.state().study.memorised_at(luke).is_some());

    // Back ends the recall, returning to the Memory page and to where you were reading.
    h.key_press_modifiers(Modifiers::COMMAND, Key::OpenBracket);
    h.run_steps(10);
    assert!(h.state().reader.recall.is_none());
    assert_eq!(h.state().pages.page, Page::Memory);
    assert_eq!(h.state().reader.location.0, genesis);
    assert_eq!(h.state().columns().len(), 2, "parallel again");

    // The trash on a hovered row stops memorising that passage.
    let row = text_at(&h, "Romans 8:38–39").expect("Romans on the page");
    h.event(Event::PointerMoved(row));
    h.run_steps(4);
    // The page's right margin is 40 pt; the trash is 28 pt, 16 pt in from the row's end.
    click(&mut h, Pos2::new(1280.0 - 40.0 - 16.0 - 14.0, row.y));
    assert!(h.state().study.memorised_at(romans).is_none());

    passages_across_chapters(&mut h);
    snoozing(&mut h);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Shift-click selects on into the next chapter, and M memorises the selection as one passage:
/// marked where it starts in each chapter, listed by its whole reference, and recalled in place
/// across both chapters. One the translation lacks a verse of, in either chapter, is skipped.
fn passages_across_chapters(h: &mut Harness<'_, BibleApp>) {
    let genesis = |c, n| VerseRef::new(BookId::GENESIS, c, n);
    let chapter = |c| ChapterIdx::new(BookId::GENESIS, c).unwrap();
    let (first, last) = (genesis(1, 30), genesis(2, 2));
    h.state_mut().settings.translation = "kjv".into();
    h.state_mut().pages.open(Page::Reader);
    h.state_mut().reader.jump(chapter(1), Some(29), false);
    h.run_steps(20);
    let at = |h: &Harness<'_, BibleApp>, verse| {
        h.state().reader.point_at(TextPos { verse, offset: 0, column: 0 }).expect("on screen")
    };
    let p = at(h, first);
    click(h, p);
    let p = at(h, last);
    h.event(Event::ModifiersChanged(Modifiers::SHIFT));
    click(h, p);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    assert_eq!(h.state().reader.selection, Some((first, last)));
    assert_eq!(
        h.state().reader.selected_refs(),
        [genesis(1, 30), genesis(1, 31), genesis(2, 1), genesis(2, 2)]
    );
    key(h, Key::Num1);
    assert!(
        h.state().study.highlight(genesis(1, 31)).is_some()
            && h.state().study.highlight(genesis(2, 1)).is_some()
    );
    key(h, Key::M);
    h.run_steps(4);
    assert!(text_at(h, "Memorising Genesis 1:30–2:2").is_some());
    let m = h.state().study.memorised_at(genesis(2, 1)).cloned().expect("memorised");
    assert_eq!((m.first, m.last), (first, last));

    // A card in the margin where it starts in each chapter.
    assert_eq!(bible_rs::reader::memorised_marks(&h.state().study, chapter(1)), [30]);
    assert_eq!(bible_rs::reader::memorised_marks(&h.state().study, chapter(2)), [1]);

    open_memory(h);
    let y = |h: &Harness<'_, BibleApp>, label: &str| text_at(h, label).unwrap_or_else(|| panic!("{label}")).y;
    assert!(text_at(h, "Genesis 1:30–2:2").is_some(), "its whole reference");
    click_text(h, "Bible order");
    assert!(y(h, "1:30–2:2") < y(h, "23:1"), "Genesis first");
    click_text(h, "Priority");

    // Recalled in place: its verses in both chapters hide, those around them dim, and one reveal
    // runs through them all.
    click_text(h, "Genesis 1:30–2:2");
    assert_eq!(recalling(h), Some(first));
    let recall = h.state().reader.recall.as_ref().unwrap();
    assert!(!recall.unavailable());
    assert!(recall.contains(chapter(1), 30) && recall.contains(chapter(2), 2));
    assert!(!recall.contains(chapter(1), 29) && !recall.contains(chapter(2), 3));
    click_text(h, "Hints: first letters");
    let dimmed = |a: f32| (0.1..0.5).contains(&a);
    let (before, start, end, after) =
        ("Behold, I have given", "every green herb", "Thus the heavens", "sanctified it");
    assert!(dimmed(ink(h, before)) && dimmed(ink(h, after)), "1:29 and 2:3 dim");
    assert_eq!((ink(h, start), ink(h, end)), (0.0, 0.0), "1:30 and 2:1 hide");
    reveal(h);
    assert!(ink(h, start) > 0.9 && ink(h, end) > 0.9, "both chapters show");
    assert!(dimmed(ink(h, before)) && dimmed(ink(h, after)));
    key(h, Key::Enter);
    assert_eq!((recalling(h), h.state().pages.page), (None, Page::Memory));
    assert_eq!(h.state().study.reviews(first).len(), 1, "graded as one passage");

    // The WEB has no Luke 17:36, so Luke 17:35–18:2 can't be recalled in it, only skipped.
    let luke = VerseRef::new(BookId(41), 17, 35);
    h.state_mut().study.memorise(luke, VerseRef::new(BookId(41), 18, 2), "kjv").unwrap();
    h.state_mut().settings.translation = "web".into();
    h.run_steps(4);
    click_text(h, "Luke 17:35–18:2");
    assert_eq!(recalling(h), Some(luke));
    assert!(h.state().reader.recall.as_ref().unwrap().unavailable());
    assert!(text_at(h, "Not all of it is in this translation").is_some() && text_at(h, "Skip").is_some());
    key(h, Key::Escape);
    assert_eq!((recalling(h), h.state().pages.page), (None, Page::Memory));

    // Default recall hints setting applies to unreviewed passages, while reviewed passages keep
    // what they last used.
    h.state_mut().settings.translation = "kjv".into();
    assert!(h.state().settings.recall_hints, "first letters by default");
    h.state_mut().settings.recall_hints = false;
    h.run_steps(4);
    click_text(h, "Luke 17:35–18:2");
    assert!(!h.state().reader.recall.as_ref().unwrap().letters, "unreviewed follows setting");
    key(h, Key::Escape);
    // Grade Genesis 1:30–2:2 once with hints, then verify it keeps hints even with setting off.
    h.state_mut().study.review(first, Grade::Good, true, bible_core::study::now()).unwrap();
    h.run_steps(4);
    click_text(h, "Genesis 1:30–2:2");
    assert!(h.state().reader.recall.as_ref().unwrap().letters, "reviewed keeps its last hints");
    key(h, Key::Escape);
    h.state_mut().settings.recall_hints = true;
}

/// A row's context menu snoozes its passage out of Suggested, to a Snoozed group last, with no
/// date; Practise passes it by, Unsnooze brings it back, and recalling it ends a snooze.
fn snoozing(h: &mut Harness<'_, BibleApp>) {
    let luke = VerseRef::new(BookId(41), 17, 35);
    let reference = "Luke 17:35–18:2";
    let y = |h: &Harness<'_, BibleApp>, label: &str| text_at(h, label).unwrap_or_else(|| panic!("{label}")).y;
    let snoozed = |h: &Harness<'_, BibleApp>| {
        h.state().study.memorised_at(luke).unwrap().is_snoozed(bible_core::study::now())
    };
    assert_eq!(h.state().pages.page, Page::Memory);
    assert!(text_at(h, "SNOOZED").is_none(), "no Snoozed group while nothing is");
    assert!(y(h, "SUGGESTED") < y(h, reference), "new, so suggested");
    assert!(text_at(h, "Snooze").is_none(), "nothing on a row at rest says Snooze");

    let row = text_at(h, reference).unwrap();
    right_click(h, row);
    assert!(text_at(h, "Unsnooze").is_none());
    click_text(h, "Snooze");
    let week = text_at(h, "1 week").expect("the Snooze submenu");
    click(h, week);
    h.run_steps(2);
    assert!(text_at(h, &format!("Snoozed {reference} for 1 week")).is_some(), "a toast says so");
    assert!(snoozed(h));
    h.run_steps(4);
    assert!(y(h, "SNOOZED") < y(h, reference), "in the Snoozed group");
    let last_group = ["SUGGESTED", "STEADY"].iter().filter_map(|g| text_at(h, g)).map(|p| p.y);
    assert!(last_group.into_iter().all(|g| g < y(h, "SNOOZED")), "Snoozed comes last");
    assert!(h.query_by_label(&format!("{reference}, Snoozed, New")).is_some());
    assert!(!shows_counts(h));
    let now = bible_core::study::now();
    let study = &h.state().study;
    let queue = bible_rs::pages::memory::practice(
        study.memorised_by(bible_core::memory::MemoryOrder::Priority, now),
        now,
    );
    assert!(!queue.is_empty() && queue.iter().all(|m| m.first != luke), "Practise passes it by");
    let only_luke = vec![study.memorised_at(luke).unwrap()];
    assert_eq!(bible_rs::pages::memory::practice(only_luke, now).len(), 1, "unless it's all there is");

    // Unsnooze brings it back.
    let row = text_at(h, reference).unwrap();
    right_click(h, row);
    click_text(h, "Unsnooze");
    assert!(!snoozed(h));
    assert!(text_at(h, "SNOOZED").is_none());
    assert!(y(h, "SUGGESTED") < y(h, reference));

    // Recalled from its row while snoozed, its grade ends the snooze.
    let row = text_at(h, reference).unwrap();
    right_click(h, row);
    click_text(h, "Snooze");
    click_text(h, "1 day");
    assert!(snoozed(h));
    click_text(h, reference);
    assert_eq!(recalling(h), Some(luke));
    reveal(h);
    key(h, Key::Enter);
    assert_eq!((recalling(h), h.state().pages.page), (None, Page::Memory));
    assert!(!snoozed(h), "a recall ends the snooze");
    assert!(text_at(h, "SNOOZED").is_none());
}

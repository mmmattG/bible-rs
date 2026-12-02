import XCTest

/// The main flows, driven through the interface. Each test starts the app with no saved data
/// (`--uitest`), so it opens at John 1 in the KJV.
final class BibleUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchArguments = ["--uitest"]
        app.launch()
        XCTAssertTrue(reference.waitForExistence(timeout: 10))
    }

    override func tearDown() {
        restoreIdleWaits()
    }

    private var reference: XCUIElement { app.buttons["reference"] }

    private func verse(_ id: String) -> XCUIElement {
        app.scrollViews["reader"].staticTexts.matching(identifier: id).firstMatch
    }

    /// Waits for the toolbar to name a chapter.
    private func expectChapter(_ title: String, file: StaticString = #filePath, line: UInt = #line) {
        let shown = NSPredicate(format: "label BEGINSWITH %@", title + ".")
        let found = XCTNSPredicateExpectation(predicate: shown, object: reference)
        XCTAssertEqual(XCTWaiter.wait(for: [found], timeout: 5), .completed, "expected \(title), saw \(reference.label)", file: file, line: line)
    }

    func testOpensAtJohnOne() {
        expectChapter("John 1")
        XCTAssertTrue(verse("John 1:1").exists)
        XCTAssertTrue(verse("John 1:1").label.contains("In the beginning was the Word"))
    }

    func testScrollingReadsOnIntoTheNextChapters() {
        for _ in 0..<12 { app.swipeUp(velocity: .fast) }
        let title = reference.label
        XCTAssertFalse(title.hasPrefix("John 1."), "still at \(title)")
        XCTAssertTrue(title.hasPrefix("John"), "left John: \(title)")
        // And back, across the chapter boundary into Luke.
        for _ in 0..<24 { app.swipeDown(velocity: .fast) }
        let shown = NSPredicate(format: "label BEGINSWITH 'Luke'")
        let back = XCTNSPredicateExpectation(predicate: shown, object: reference)
        XCTAssertEqual(XCTWaiter.wait(for: [back], timeout: 5), .completed, "saw \(reference.label)")
    }

    func testJumpsToATypedReference() {
        reference.tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.tap()
        field.typeText("rom 8:28\n")
        expectChapter("Romans 8")
        XCTAssertTrue(verse("Romans 8:28").waitForExistence(timeout: 3))
        XCTAssertTrue(verse("Romans 8:28").isHittable)
    }

    func testRotatingKeepsYourPlace() {
        addTeardownBlock { XCUIDevice.shared.orientation = .portrait }
        reference.tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.tap()
        field.typeText("rom 8:28\n")
        expectChapter("Romans 8")
        XCTAssertTrue(verse("Romans 8:28").waitForExistence(timeout: 3))
        for orientation in [UIDeviceOrientation.landscapeLeft, .portrait] {
            XCUIDevice.shared.orientation = orientation
            sleep(1)
            expectChapter("Romans 8")
            XCTAssertTrue(verse("Romans 8:28").isHittable, "Romans 8:28 left the screen at orientation \(orientation.rawValue)")
        }
    }

    func testRotatingKeepsJudeChapterStart() {
        expectRotationKeepsChapterStart("jude 1", title: "Jude 1")
    }

    func testRotatingKeepsRomansChapterStart() {
        expectRotationKeepsChapterStart("rom 8", title: "Romans 8")
    }

    private func expectRotationKeepsChapterStart(_ query: String, title: String) {
        addTeardownBlock { XCUIDevice.shared.orientation = .portrait }
        reference.tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.tap()
        field.typeText(query + "\n")
        expectChapter(title)
        for orientation in [UIDeviceOrientation.landscapeLeft, .portrait] {
            XCUIDevice.shared.orientation = orientation
            sleep(1)
            let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
            shot.name = "\(title)-orientation-\(orientation.rawValue)"
            shot.lifetime = .keepAlways
            add(shot)
            expectChapter(title)
            XCTAssertTrue(verse("\(title):1").isHittable, "Chapter start left the screen")
        }
    }

    func testReferenceRemainsUsableAtAccessibilityTextSize() {
        for (size, category) in [
            ("Default", "UICTContentSizeCategoryL"),
            ("AX-XL", "UICTContentSizeCategoryAccessibilityXL"),
            ("AX-XXXL", "UICTContentSizeCategoryAccessibilityXXXL"),
        ] {
            app.terminate()
            app.launchArguments = ["--uitest", "-UIPreferredContentSizeCategoryName", category]
            app.launch()
            XCTAssertTrue(reference.waitForExistence(timeout: 10))
            for (query, title, short) in [
                ("luke 24", "Luke 24", "Luke 24"),
                ("song 8", "Song of Solomon 8", "Song 8"),
                ("1 thess 5", "1 Thessalonians 5", "1 Thess 5"),
                ("lam 5", "Lamentations 5", "Lam 5"),
            ] {
                reference.tap()
                let field = app.searchFields.firstMatch
                XCTAssertTrue(field.waitForExistence(timeout: 3))
                field.tap()
                field.typeText(query + "\n")
                expectChapter(title)
                // The value comes from the chosen ViewThatFits label, not the full VoiceOver label.
                let visible = reference.value as? String
                let font = UIFont.preferredFont(forTextStyle: .headline, compatibleWith: UITraitCollection(
                    preferredContentSizeCategory: size == "Default" ? .large : .extraExtraLarge))
                let fullWidth = (title as NSString).size(withAttributes: [.font: font]).width
                let shortWidth = (short as NSString).size(withAttributes: [.font: font]).width
                let measurement = XCTAttachment(string: "\(size), \(title), visible=\(visible ?? "nil"), fullWidth=\(fullWidth), shortWidth=\(shortWidth), reference=\(reference.frame), translation=\(app.buttons["translation"].frame), search=\(app.buttons["search"].frame), app=\(app.frame)")
                measurement.name = "Toolbar measurement-\(size)-\(title)"
                measurement.lifetime = .keepAlways
                add(measurement)
                let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
                shot.name = "Toolbar-\(size)-\(title)"
                shot.lifetime = .keepAlways
                add(shot)
                XCTAssertTrue(visible == title || visible == short, "Unexpected visible reference: \(visible ?? "nil")")
                if query == "luke 24" || (size == "Default" && app.frame.width >= 402 && query == "lam 5") {
                    XCTAssertEqual(visible, title, "Use the full reference when it fits at \(size)")
                }
                if app.frame.width <= 375 && size != "Default" && query != "luke 24" {
                    XCTAssertEqual(visible, short, "Use a readable abbreviation at \(size)")
                }
                let labelWidth = visible == title ? fullWidth : shortWidth
                XCTAssertEqual(reference.frame.width, max(44, labelWidth + 26), accuracy: 1,
                               "Size the reference pill to its visible label")
                XCTAssertEqual(reference.frame.height, 44, accuracy: 1)
                XCTAssertGreaterThanOrEqual(reference.frame.width, 44)
                XCTAssertLessThanOrEqual(reference.frame.maxX, app.buttons["translation"].frame.minX)
                XCTAssertLessThanOrEqual(app.buttons["translation"].frame.maxX, app.buttons["search"].frame.minX)
                for id in ["reference", "translation", "search", "settings", "study"] {
                    XCTAssertTrue(app.buttons[id].isHittable, id)
                }
            }
        }
    }

    func testBookDrawerOpensFromTheMiddleAndClosesWithoutMoving() {
        let first = verse("John 1:1")
        let y = first.frame.minY
        swipeReaderRight()
        XCTAssertTrue(app.buttons["close-books"].waitForExistence(timeout: 3))
        app.buttons["close-books"].tap()
        expectChapter("John 1")
        XCTAssertEqual(first.frame.minY, y, accuracy: 2)

        reference.tap()
        XCTAssertTrue(app.buttons["close-books"].waitForExistence(timeout: 3))
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.7, dy: 0.45))
        start.press(forDuration: 0, thenDragTo: start.withOffset(CGVector(dx: -260, dy: 0)))
        XCTAssertTrue(reference.waitForExistence(timeout: 3))
        XCTAssertTrue(reference.isHittable)
        XCTAssertEqual(first.frame.minY, y, accuracy: 2)
    }

    func testBookDrawerCancellationKeepsVerseSelection() {
        verse("John 1:1").tap()
        XCTAssertTrue(app.selectionAction("Clear selection").exists)
        swipeReaderRight()
        XCTAssertTrue(app.buttons["close-books"].waitForExistence(timeout: 3))
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.96, dy: 0.5)).tap()
        XCTAssertTrue(app.selectionAction("Clear selection").waitForExistence(timeout: 3))
    }

    func testBookDrawerDoesNotOpenForVerticalOrShortDrags() {
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.55))
        start.press(forDuration: 0, thenDragTo: start.withOffset(CGVector(dx: 15, dy: -200)))
        XCTAssertFalse(app.buttons["close-books"].exists)
        start.press(
            forDuration: 0, thenDragTo: start.withOffset(CGVector(dx: 35, dy: 0)),
            withVelocity: .slow, thenHoldForDuration: 0.2)
        XCTAssertFalse(app.buttons["close-books"].exists)
    }

    func testRecallSwipeRevealsAndHidesThePassageWithoutOpeningBooks() {
        startRecall()
        XCTAssertTrue(app.staticTexts["Say it from memory, then tap or swipe to check"].waitForExistence(timeout: 3))
        verse("John 1:1").tap()
        XCTAssertTrue(app.staticTexts["Tap for the next word"].waitForExistence(timeout: 3))
        revealRecall()
        XCTAssertTrue(app.buttons["grade-Good"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["close-books"].exists, "the swipe opened Books")

        swipeAcrossReader(from: 0.96, to: 0.04)
        XCTAssertTrue(app.staticTexts["Say it from memory, then tap or swipe to check"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["grade-Good"].exists, "hidden again, there's nothing to grade")
        XCTAssertFalse(app.buttons["close-books"].exists)
    }

    func testRecallKeepsItsPlaceWhenBooksOpensFromTheReference() {
        startRecall()
        verse("John 1:1").tap()
        XCTAssertTrue(app.staticTexts["Tap for the next word"].waitForExistence(timeout: 3))
        reference.tap()
        XCTAssertTrue(app.buttons["close-books"].waitForExistence(timeout: 3))
        app.buttons["close-books"].tap()
        XCTAssertTrue(app.staticTexts["Tap for the next word"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.buttons["end-recall"].exists)
        XCTAssertFalse(app.buttons["grade-Good"].exists)
    }

    /// Swipes right across the page until the whole passage shows.
    private func revealRecall() {
        let good = app.buttons["grade-Good"]
        for _ in 0..<3 where !good.exists {
            swipeAcrossReader(from: 0.04, to: 0.96)
        }
    }

    private func swipeAcrossReader(from: CGFloat, to: CGFloat) {
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: from, dy: 0.45))
        let end = app.coordinate(withNormalizedOffset: CGVector(dx: to, dy: 0.45))
        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .default, thenHoldForDuration: 0.2)
    }

    func testMemoryPutsSuggestedFirstAndRecallsTheTappedPassageAlone() {
        memorise("John 1:1")
        memorise("John 1:3")
        openMemory()
        XCTAssertEqual(app.segmentedControls.buttons["Priority"].isSelected, true, "the default order")
        let first = app.buttons["memory-John 1:1"]
        let third = app.buttons["memory-John 1:3"]
        XCTAssertTrue(third.waitForExistence(timeout: 3))
        XCTAssertEqual(third.label, "John 1:3")
        XCTAssertFalse(third.label.contains("All things"), "the list gave the passage away")
        XCTAssertEqual(third.value as? String, "Suggested, New")
        XCTAssertTrue(app.staticTexts["Suggested"].exists)
        XCTAssertFalse(app.staticTexts["Steady"].exists, "an empty section stays hidden")
        XCTAssertEqual(app.buttons["practise"].label, "Practise")
        app.segmentedControls.buttons["Bible order"].tap()
        XCTAssertTrue(app.buttons["practise-John"].waitForExistence(timeout: 3))
        XCTAssertEqual(app.buttons["practise-John"].label, "Practise John", "the book has suggested passages")
        app.segmentedControls.buttons["Priority"].tap()

        third.tap()
        XCTAssertTrue(app.staticTexts["John 1:3"].waitForExistence(timeout: 3), "recalls the passage tapped")
        XCTAssertFalse(app.staticTexts["1 of 2"].exists, "no counter")
        revealRecall()
        let good = app.buttons["grade-Good"]
        XCTAssertTrue(good.waitForExistence(timeout: 3))
        XCTAssertEqual(good.label, "Good", "no date on the grade")
        good.tap()

        XCTAssertTrue(app.navigationBars["Memory"].waitForExistence(timeout: 3), "back to Memory once graded")
        XCTAssertFalse(app.buttons["end-recall"].exists, "just the passage tapped")
        XCTAssertTrue(third.waitForExistence(timeout: 3))
        XCTAssertEqual(third.value as? String, "Steady, Effortful", "recalled with hints, so still effortful")
        XCTAssertTrue(app.staticTexts["Steady"].exists)
        XCTAssertLessThan(first.frame.minY, third.frame.minY, "suggested leads")
        for text in ["%", "was at", "Recalled"] {
            let shown = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
            XCTAssertFalse(shown.exists, "no \(text)")
        }

        app.buttons["practise"].tap()
        XCTAssertTrue(app.staticTexts["John 1:1"].waitForExistence(timeout: 3), "only what's suggested")
        revealRecall()
        XCTAssertTrue(good.waitForExistence(timeout: 3))
        good.tap()
        XCTAssertTrue(app.navigationBars["Memory"].waitForExistence(timeout: 3), "the queue ends in Memory")
        XCTAssertTrue(app.buttons["practise"].waitForExistence(timeout: 3))
        XCTAssertEqual(app.buttons["practise"].label, "Practise all", "nothing is suggested")

        app.segmentedControls.buttons["Bible order"].tap()
        XCTAssertTrue(app.staticTexts["John"].waitForExistence(timeout: 3), "grouped under the book")
        XCTAssertTrue(app.buttons["practise-John"].exists)
        XCTAssertEqual(app.buttons["practise-John"].label, "Practise all of John", "nothing in the book is suggested")
        XCTAssertEqual(first.label, "John 1:1")
        XCTAssertLessThan(first.frame.minY, third.frame.minY)

        app.buttons["practise-John"].tap()
        XCTAssertTrue(app.staticTexts["John 1:1"].waitForExistence(timeout: 3), "the book from its start")
        app.buttons["end-recall"].tap()
        XCTAssertTrue(app.navigationBars["Memory"].waitForExistence(timeout: 3), "Back returns to Memory")
    }

    func testSnoozeTakesAPassageOutOfSuggestedUntilUnsnoozed() {
        memorise("John 1:1")
        memorise("John 1:3")
        openMemory()
        let first = app.buttons["memory-John 1:1"]
        let third = app.buttons["memory-John 1:3"]
        XCTAssertTrue(third.waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Snooze"].exists, "nothing on a row at rest")
        XCTAssertFalse(app.staticTexts["Snoozed"].exists, "no Snoozed section while nothing is")

        third.swipeLeft()
        let snooze = app.buttons["Snooze"]
        XCTAssertTrue(snooze.waitForExistence(timeout: 3), "tucked in the swipe actions")
        snooze.tap()
        let week = app.buttons["1 week"]
        XCTAssertTrue(week.waitForExistence(timeout: 3))
        XCTAssertTrue(app.buttons["3 days"].exists && app.buttons["1 month"].exists)
        week.tap()
        XCTAssertTrue(app.staticTexts["Snoozed"].waitForExistence(timeout: 3))
        expectValue(third, "Snoozed, New")
        XCTAssertEqual(first.value as? String, "Suggested, New")
        XCTAssertLessThan(first.frame.minY, third.frame.minY, "snoozed goes last")
        for text in ["week", "day", "until"] {
            let list = app.collectionViews.firstMatch
            let shown = list.staticTexts.matching(NSPredicate(format: "label CONTAINS[c] %@", text)).firstMatch
            XCTAssertFalse(shown.exists, "no \(text) on the list")
        }

        // Practise passes it by.
        app.buttons["practise"].tap()
        XCTAssertTrue(app.staticTexts["John 1:1"].waitForExistence(timeout: 3))
        revealRecall()
        let good = app.buttons["grade-Good"]
        XCTAssertTrue(good.waitForExistence(timeout: 3))
        good.tap()
        XCTAssertTrue(app.navigationBars["Memory"].waitForExistence(timeout: 3), "John 1:3 stayed snoozed")
        expectValue(third, "Snoozed, New")

        // Its context menu unsnoozes it.
        third.press(forDuration: 1.0)
        let unsnooze = app.buttons["Unsnooze"]
        XCTAssertTrue(unsnooze.waitForExistence(timeout: 3))
        unsnooze.tap()
        expectValue(third, "Suggested, New")
        XCTAssertFalse(app.staticTexts["Snoozed"].exists)
    }

    private func expectValue(_ element: XCUIElement, _ value: String, file: StaticString = #filePath, line: UInt = #line) {
        let shown = XCTNSPredicateExpectation(predicate: NSPredicate(format: "value == %@", value), object: element)
        XCTAssertEqual(XCTWaiter.wait(for: [shown], timeout: 3), .completed, "saw \(element.value ?? "nothing")", file: file, line: line)
    }

    func testRecallHintsBelongToThePassageAndCountOnceShown() {
        memorise("John 1:1")
        openMemory()
        let row = app.buttons["memory-John 1:1"]
        XCTAssertTrue(row.waitForExistence(timeout: 3))
        row.tap()
        let hints = app.buttons["recall-hints"]
        XCTAssertTrue(hints.waitForExistence(timeout: 3))
        XCTAssertEqual(hints.value as? String, "First letters", "a new passage starts with hints")
        chooseHints("No hints")
        XCTAssertEqual(hints.value as? String, "No hints")
        revealRecall()
        XCTAssertTrue(app.buttons["grade-Good"].waitForExistence(timeout: 3))
        app.buttons["grade-Good"].tap()

        XCTAssertTrue(row.waitForExistence(timeout: 3))
        row.tap()
        XCTAssertTrue(hints.waitForExistence(timeout: 3))
        XCTAssertEqual(hints.value as? String, "No hints", "it starts as it was last recalled")
        verse("John 1:1").tap()
        XCTAssertTrue(app.staticTexts["Tap for the next word"].waitForExistence(timeout: 3))
        chooseHints("First letters")
        revealRecall()
        XCTAssertTrue(app.buttons["grade-Again"].waitForExistence(timeout: 3))
        app.buttons["grade-Again"].tap()

        XCTAssertTrue(row.waitForExistence(timeout: 3), "single-passage recall returns to Memory even on Again")
        XCTAssertEqual(row.value as? String, "Suggested, Again, Effortful")
        row.tap()
        XCTAssertTrue(hints.waitForExistence(timeout: 3))
        XCTAssertEqual(hints.value as? String, "First letters", "turned on midway, the recall counted as hinted")

        verse("John 1:1").tap()
        XCTAssertTrue(app.staticTexts["Tap for the next word"].waitForExistence(timeout: 3))
        swipeAcrossReader(from: 0.96, to: 0.04)
        XCTAssertTrue(app.staticTexts["Say it from memory, then tap or swipe to check"].waitForExistence(timeout: 3))
        chooseHints("No hints")
        revealRecall()
        XCTAssertTrue(app.buttons["grade-Good"].waitForExistence(timeout: 3))
        app.buttons["grade-Good"].tap()

        XCTAssertTrue(row.waitForExistence(timeout: 3))
        let state = row.value as? String ?? ""
        XCTAssertTrue(state.hasSuffix("Effortful"), "a word shown with first letters, then hidden, still counts")
        row.tap()
        XCTAssertTrue(hints.waitForExistence(timeout: 3))
        XCTAssertEqual(hints.value as? String, "First letters", "hidden again before turning them off, still hinted")
        app.buttons["end-recall"].tap()
        XCTAssertTrue(row.waitForExistence(timeout: 3))
    }

    func testMemorisesAndRecallsAcrossAChapterBoundary() {
        reference.tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.tap()
        field.typeText("gen 1:31\n")
        expectChapter("Genesis 1")
        let end = verse("Genesis 1:31")
        let start = verse("Genesis 2:1")
        XCTAssertTrue(end.waitForExistence(timeout: 3))
        XCTAssertTrue(start.waitForExistence(timeout: 3))
        end.tap()
        let clear = app.buttons["Clear selection"]
        if !clear.waitForExistence(timeout: 2) { end.tap() }
        XCTAssertTrue(clear.waitForExistence(timeout: 3))
        start.tap()
        XCTAssertTrue(app.staticTexts["Genesis 1:31–2:1"].waitForExistence(timeout: 3), "one passage across the chapters")
        app.selectionAction("Memorise").tap()
        let saved = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: clear)
        XCTAssertEqual(XCTWaiter.wait(for: [saved], timeout: 3), .completed)

        openMemory()
        let row = app.buttons["memory-Genesis 1:31–2:1"]
        XCTAssertTrue(row.waitForExistence(timeout: 3))
        XCTAssertEqual(row.label, "Genesis 1:31–2:1")
        let bibleOrder = app.segmentedControls.buttons["Bible order"]
        bibleOrder.tap()
        // A tap while Memory still slides in is lost.
        if !app.buttons["practise-Genesis"].waitForExistence(timeout: 2) { bibleOrder.tap() }
        XCTAssertTrue(app.buttons["practise-Genesis"].waitForExistence(timeout: 3))
        XCTAssertTrue(row.staticTexts["1:31–2:1"].exists, "listed under Genesis by chapter and verses")
        app.segmentedControls.buttons["Priority"].tap()

        row.tap()
        XCTAssertTrue(app.staticTexts["Genesis 1:31–2:1"].waitForExistence(timeout: 3))
        XCTAssertTrue(verse("Genesis 2:1").waitForExistence(timeout: 3))
        XCTAssertTrue(verse("Genesis 2:1").label.contains("Hidden while recalling"), "the next chapter is hidden too")
        XCTAssertFalse(verse("Genesis 2:2").label.contains("Hidden while recalling"), "only the passage")
        verse("Genesis 1:31").tap()
        XCTAssertTrue(app.staticTexts["Tap for the next word"].waitForExistence(timeout: 3))
        revealRecall()
        let good = app.buttons["grade-Good"]
        XCTAssertTrue(good.waitForExistence(timeout: 3), "revealed on into Genesis 2")
        XCTAssertTrue(verse("Genesis 2:1").label.contains("the heavens and the earth were finished"))
        good.tap()
        XCTAssertTrue(app.navigationBars["Memory"].waitForExistence(timeout: 3))
        XCTAssertTrue(row.waitForExistence(timeout: 3))
        XCTAssertTrue((row.value as? String ?? "").hasPrefix("Steady"), "graded as one passage")
    }

    private func chooseHints(_ choice: String) {
        app.buttons["recall-hints"].tap()
        let item = app.buttons[choice]
        XCTAssertTrue(item.waitForExistence(timeout: 3))
        item.tap()
    }

    private func openMemory() {
        let study = app.buttons["study"]
        XCTAssertTrue(study.waitForExistence(timeout: 3))
        study.tap()
        let memory = app.buttons["memory"]
        XCTAssertTrue(memory.waitForExistence(timeout: 3))
        memory.tap()
    }

    private func startRecall() {
        memorise("John 1:1")
        openMemory()
        let practise = app.buttons["practise"]
        XCTAssertTrue(practise.waitForExistence(timeout: 3))
        practise.tap()
        XCTAssertTrue(app.buttons["end-recall"].waitForExistence(timeout: 3))
    }

    private func memorise(_ reference: String) {
        let first = verse(reference)
        XCTAssertTrue(first.waitForExistence(timeout: 3))
        first.tap()
        let clear = app.buttons["Clear selection"]
        if !clear.waitForExistence(timeout: 2) { first.tap() }
        XCTAssertTrue(clear.waitForExistence(timeout: 3))
        let memorise = app.buttons["Memorise"]
        let ready = XCTNSPredicateExpectation(predicate: NSPredicate(format: "hittable == true"), object: memorise)
        XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 3), .completed)
        memorise.tap()
        let saved = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: clear)
        XCTAssertEqual(XCTWaiter.wait(for: [saved], timeout: 3), .completed)
    }

    private func swipeReaderRight() {
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.35, dy: 0.45))
        start.press(forDuration: 0, thenDragTo: start.withOffset(CGVector(dx: 230, dy: 0)))
    }

    func testPicksABookAndChapter() {
        reference.tap()
        let layout = app.buttons["book-layout"]
        XCTAssertTrue(layout.waitForExistence(timeout: 3))
        XCTAssertEqual(layout.value as? String, "All books", "the default")
        let romans = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Romans'")).firstMatch
        for _ in 0..<6 where !romans.exists {
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.45, dy: 0.7))
            start.press(forDuration: 0, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -100)), withVelocity: .slow, thenHoldForDuration: 0)
        }
        XCTAssertTrue(romans.waitForExistence(timeout: 3))
        romans.tap()
        let twelve = app.buttons["Romans 12"]
        XCTAssertTrue(twelve.waitForExistence(timeout: 3))
        twelve.tap()
        expectChapter("Romans 12")
        XCTAssertTrue(verse("Romans 12:1").label.contains("living sacrifice"))
    }

    /// Opens Books and switches it to sections.
    private func showSections() {
        reference.tap()
        let layout = app.buttons["book-layout"]
        XCTAssertTrue(layout.waitForExistence(timeout: 3))
        layout.tap()
        let sections = app.buttons["Sections"]
        // The menu can miss a tap made while Books is still sliding in.
        if !sections.waitForExistence(timeout: 2) { layout.tap() }
        XCTAssertTrue(sections.waitForExistence(timeout: 3))
        sections.tap()
    }

    func testPicksFromSections() {
        showSections()
        // Sections open on John's: the Gospels and Acts unfolded, with John's chapters beneath John.
        let john = app.buttons["John"]
        XCTAssertTrue(app.buttons["John 3"].waitForExistence(timeout: 3))
        XCTAssertEqual(app.buttons["Gospels and Acts"].value as? String, "Expanded, has the chapter you're reading")
        XCTAssertTrue(john.isSelected)
        XCTAssertEqual(app.buttons["John 1"].frame.minY, john.frame.maxY, accuracy: 12, "chapters sit under their book")
        XCTAssertGreaterThan(app.buttons["Acts"].frame.minY, app.buttons["John 21"].frame.maxY, "and above the next book")
        let pauline = app.buttons["Pauline Epistles"]
        pauline.tap()
        let romans = app.buttons["Romans"]
        XCTAssertTrue(romans.waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Romans 1"].exists, "a section opens to its books alone")
        XCTAssertFalse(john.exists, "one section is open at a time")
        romans.tap()
        XCTAssertTrue(app.buttons["Romans 1"].waitForExistence(timeout: 3))
        pauline.tap()
        XCTAssertTrue(romans.waitForNonExistence(timeout: 3), "the open section folds")
        XCTAssertFalse(app.buttons["Romans 1"].exists, "its chapters fold with it")
        pauline.tap()
        let galatians = app.buttons["Galatians"]
        XCTAssertTrue(galatians.waitForExistence(timeout: 3))
        galatians.tap()
        let five = app.buttons["Galatians 5"]
        XCTAssertTrue(five.waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Romans 1"].exists, "only the chosen book shows chapters")
        XCTAssertEqual(app.buttons["Galatians 1"].frame.minY, galatians.frame.maxY, accuracy: 12)
        XCTAssertLessThan(
            app.buttons["Galatians 1"].frame.minX, galatians.frame.minX - 40, "chapters take the full width")
        five.tap()
        expectChapter("Galatians 5")
        XCTAssertTrue(verse("Galatians 5:22").label.contains("fruit of the Spirit"))

        // The choice is kept.
        reference.tap()
        XCTAssertTrue(app.buttons["book-layout"].waitForExistence(timeout: 3))
        XCTAssertEqual(app.buttons["book-layout"].value as? String, "Sections")
    }

    func testOneChapterBooksOpenFromTheirSection() {
        showSections()
        let general = app.buttons["General Epistles"]
        XCTAssertTrue(general.waitForExistence(timeout: 3))
        general.tap()
        app.buttons["Jude"].tap()
        expectChapter("Jude 1")
    }

    func testPsalmsOpenFromAReference() {
        reference.tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.tap()
        field.typeText("ps 23\n")
        expectChapter("Psalm 23")
        XCTAssertTrue(verse("Psalm 23:1").waitForExistence(timeout: 3))
        XCTAssertTrue(verse("Psalm 23:1").label.contains("shepherd"))
    }

    func testSwitchesTranslation() {
        XCTAssertTrue(verse("John 1:5").label.contains("shineth in darkness"))
        app.buttons["translation"].tap()
        let web = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'WEB'")).firstMatch
        XCTAssertTrue(web.waitForExistence(timeout: 3))
        web.tap()
        let switched = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label CONTAINS 'shines in the darkness'"), object: verse("John 1:5"))
        XCTAssertEqual(XCTWaiter.wait(for: [switched], timeout: 5), .completed, verse("John 1:5").label)
        expectChapter("John 1")
    }

    func testReopensWhereYouLeftOff() {
        reference.tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.tap()
        field.typeText("rom 8:28\n")
        expectChapter("Romans 8")
        app.buttons["translation"].tap()
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'BSB'")).firstMatch.tap()

        XCUIDevice.shared.press(.home)
        app.terminate()
        app.launchArguments = ["--uitest", "--keep-data"]
        app.launch()
        XCTAssertTrue(reference.waitForExistence(timeout: 10))
        expectChapter("Romans 8")
        XCTAssertTrue(verse("Romans 8:28").isHittable)
        XCTAssertTrue(app.buttons["translation"].label.contains("Berean"), app.buttons["translation"].label)
    }

    func testSearchFindsAndOpensAVerse() {
        app.buttons["search"].tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.typeText("love one another")
        let hit = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'John 13:34'")).firstMatch
        XCTAssertTrue(hit.waitForExistence(timeout: 5))
        hit.tap()
        expectChapter("John 13")
        XCTAssertTrue(verse("John 13:34").isHittable)
    }

    func testSearchLoadsMoreAsYouScroll() {
        app.buttons["search"].tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.typeText("lamb\n")
        XCTAssertTrue(row("Genesis 21:28").waitForExistence(timeout: 5))
        // The last of 175 hits, on the fourth page.
        let last = row("Revelation 22:3")
        for _ in 0..<40 where !last.exists { app.swipeUp(velocity: .fast) }
        XCTAssertTrue(last.exists)
    }

    func testMisspelledSearchOffersASuggestion() {
        app.buttons["search"].tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.typeText("bethsaida pool")
        let suggestion = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Search “bethesda pool”'")).firstMatch
        XCTAssertTrue(suggestion.waitForExistence(timeout: 5))
        suggestion.tap()
        XCTAssertTrue(
            app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'John 5:2'")).firstMatch.waitForExistence(timeout: 5))
    }

    func testHighlightBookmarkAndNoteShowInStudy() {
        let first = verse("John 1:1")
        first.tap()
        app.selectionAction("Highlight Green").tap()

        first.tap()
        app.selectionAction("Bookmark").tap()

        verse("John 1:3").tap()
        app.selectionAction("Note").tap()
        let note = app.textFields["Write a note"].exists ? app.textFields["Write a note"] : app.textViews.firstMatch
        XCTAssertTrue(note.waitForExistence(timeout: 3))
        note.typeText("All things, without exception.")
        app.buttons["Save"].tap()

        app.buttons["study"].tap()
        XCTAssertTrue(row("John 1:1").waitForExistence(timeout: 3), "bookmark listed")
        app.buttons["Highlights"].tap()
        XCTAssertTrue(row("John 1:1").waitForExistence(timeout: 3), "highlight listed")
        app.buttons["Notes"].tap()
        XCTAssertTrue(row("John 1:3").waitForExistence(timeout: 3), "note listed")
        XCTAssertTrue(row("John 1:3").label.contains("without exception"))
    }

    func testCopiesAVerseWithItsReference() {
        verse("John 1:4").tap()
        app.selectionAction("Copy").tap()
        XCTAssertTrue(app.staticTexts["Copied John 1:4"].waitForExistence(timeout: 3))
    }

    func testThemeAndTextSizeApplyAtOnce() {
        app.buttons["settings"].tap()
        app.buttons["Dark theme"].tap()
        let slider = app.sliders["Text size"]
        XCTAssertTrue(slider.waitForExistence(timeout: 3))
        slider.adjust(toNormalizedSliderPosition: 0.9)
        app.buttons["Done"].tap()
        expectChapter("John 1")
        XCTAssertTrue(verse("John 1:1").exists)
    }

    func testStudyLibraryToggleDefaultsOff() {
        app.buttons["settings"].tap()
        let toggle = app.switches["study-library-icloud"]
        for _ in 0..<12 where !toggle.exists || !toggle.isHittable {
            app.swipeUp()
        }
        XCTAssertTrue(toggle.waitForExistence(timeout: 3), "Study Library toggle should be in Settings")
        XCTAssertEqual(toggle.value as? String, "0", "Study Library should be off by default")
        saveStudyLibraryScreenshot("settings-study-library-off")

        // The Form row is wider than the switch; a center tap can miss the control.
        if toggle.isHittable {
            toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
        } else {
            toggle.tap()
        }
        let turnedOn = NSPredicate(format: "value == %@", "1")
        let wait = XCTNSPredicateExpectation(predicate: turnedOn, object: toggle)
        XCTAssertEqual(
            XCTWaiter.wait(for: [wait], timeout: 3), .completed, "toggle stayed \(toggle.value ?? "nil")")
        let status = app.descendants(matching: .any)["study-library-status"]
        XCTAssertTrue(status.waitForExistence(timeout: 5))
        // Simulator (and a signed-out phone) cannot reach the ubiquity container.
        let shown = status.label
        XCTAssertFalse(shown.isEmpty)
        XCTAssertTrue(
            shown.contains("iCloud") || shown.contains("Waiting") || shown.contains("Synced")
                || shown.contains("Offline") || shown.contains("Couldn’t"),
            "unexpected status: \(shown)"
        )
        XCTAssertTrue(app.buttons["study-library-sync-now"].waitForExistence(timeout: 3))
        saveStudyLibraryScreenshot("settings-study-library-on")
    }

    func testStudyLibrarySyncsWithAChosenFolder() throws {
        let folder = URL(fileURLWithPath: "/tmp/bible-ios-chosen-library-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        app.terminate()
        app.launchArguments = ["--uitest", "--study-library-folder", folder.path]
        app.launch()
        XCTAssertTrue(reference.waitForExistence(timeout: 10))

        app.buttons["settings"].tap()
        let toggle = app.switches["study-library-icloud"]
        for _ in 0..<12 where !toggle.exists || !toggle.isHittable {
            app.swipeUp()
        }
        toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.92, dy: 0.5)).tap()
        let row = app.descendants(matching: .any)["study-library-folder"]
        XCTAssertTrue(row.waitForExistence(timeout: 3))
        XCTAssertTrue(row.label.contains(folder.lastPathComponent), row.label)

        let marker = folder.appendingPathComponent("library.json").path
        let created = expectation(
            for: NSPredicate { _, _ in FileManager.default.fileExists(atPath: marker) }, evaluatedWith: nil)
        wait(for: [created], timeout: 20)
        saveStudyLibraryScreenshot("settings-study-library-chosen-folder")
    }

    private func saveStudyLibraryScreenshot(_ name: String) {
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
        let dir = URL(fileURLWithPath: "/tmp/bible-ios-study-library")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: dir.appendingPathComponent("\(name).png"))
    }

    func testScrollingDoesNotHitch() {
        let options = XCTMeasureOptions()
        options.iterationCount = 5
        measure(metrics: [XCTOSSignpostMetric.scrollDecelerationMetric], options: options) {
            app.swipeUp(velocity: .fast)
        }
    }

    func testTouchesMidGlideKeepScrolling() throws {
        try skipIdleWaits()
        // Each flick lands while the one before still glides.
        for _ in 0..<3 { expectScroll { flick() } }
        expectScroll {
            flick()
            drag()
        }
        // And once it has settled.
        sleep(2)
        expectScroll { drag() }
    }

    private func flick() {
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7))
        start.press(
            forDuration: 0, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -220)), withVelocity: .fast,
            thenHoldForDuration: 0)
    }

    private func drag() {
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.7))
        start.press(
            forDuration: 0, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -220)), withVelocity: .slow,
            thenHoldForDuration: 0.3)
    }

    /// Checks that a gesture moves the text, by the first verse of the chapter in the toolbar.
    private func expectScroll(_ gesture: () -> Void, file: StaticString = #filePath, line: UInt = #line) {
        let chapter = reference.label.components(separatedBy: ".").first ?? ""
        let anchor = verse(chapter + ":1")
        XCTAssertTrue(anchor.exists, "no \(chapter):1 to measure by", file: file, line: line)
        let before = anchor.frame.minY
        gesture()
        XCTAssertGreaterThan(before - anchor.frame.minY, 20, "the text didn't move", file: file, line: line)
    }

    private var skippedWaits: [(method: Method, original: IMP)] = []

    /// XCTest waits for the app to go still before each gesture, so it never touches the reader
    /// mid-glide, as a thumb often does. This turns the wait off, in the test runner only, until
    /// the test ends. It's private to XCTest: if a version of Xcode renames it, the test skips.
    private func skipIdleWaits() throws {
        let names = [
            "waitForQuiescenceIncludingAnimationsIdle:",
            "waitForQuiescenceIncludingAnimationsIdle:isPreEvent:",
            "waitForQuiescenceIncludingAnimationsIdle:usingActivity:isPreEvent:",
        ]
        let process: AnyClass? = NSClassFromString("XCUIApplicationProcess")
        for name in names {
            guard let process, let method = class_getInstanceMethod(process, NSSelectorFromString(name)) else { continue }
            // Each takes one to three flags, after self and the selector.
            let noWait: AnyObject
            switch method_getNumberOfArguments(method) {
            case 3:
                let block: @convention(block) (AnyObject, Bool) -> Void = { _, _ in }
                noWait = block as AnyObject
            case 4:
                let block: @convention(block) (AnyObject, Bool, Bool) -> Void = { _, _, _ in }
                noWait = block as AnyObject
            case 5:
                let block: @convention(block) (AnyObject, Bool, Bool, Bool) -> Void = { _, _, _, _ in }
                noWait = block as AnyObject
            default:
                continue
            }
            skippedWaits.append((method, method_setImplementation(method, imp_implementationWithBlock(noWait))))
        }
        if skippedWaits.isEmpty { throw XCTSkip("XCTest's idle wait has changed; this test can't turn it off") }
    }

    private func restoreIdleWaits() {
        for wait in skippedWaits { method_setImplementation(wait.method, wait.original) }
        skippedWaits = []
    }

    private func row(_ reference: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", reference)).firstMatch
    }
}

extension XCUIApplication {
    /// A button in the selection bar, once the bar has slid into place (0.28 s): a tap while it
    /// moves lands on the text behind it.
    func selectionAction(_ label: String) -> XCUIElement {
        let button = buttons[label]
        XCTAssertTrue(button.waitForExistence(timeout: 3), label)
        usleep(400_000)
        return button
    }
}

import XCTest

/// Lane G (ENG-9434): touch selection polish on iPad. Builds on lane C's
/// fixtures and helpers (SelectionTests.swift): `scripts/ios-uitest-selection.sh`
/// copies fresh fixtures, lets the runner read the pasteboard, and runs these
/// with a `G-` screenshot per step.
/// Coordinates are points on a 13-inch iPad Pro in portrait (1032 x 1376).
extension MarkieSpikeTests {
    /// The app's data folder: SPIKE_DOC is <data>/Documents/Markie/iPad-spike.md.
    var dataFolder: URL? {
        guard let doc = env["SPIKE_DOC"] else { return nil }
        return URL(fileURLWithPath: doc).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }

    /// The pasteboard's text, as the runner reads it. The script lets the
    /// runner paste from other apps, so no prompt stops the read.
    func pasteboardText() -> String {
        UIPasteboard.general.string ?? ""
    }

    /// Copies the selection from the edit menu, then returns what was copied.
    func copySelection(_ name: String) -> String {
        UIPasteboard.general.string = ""
        guard app.menuItems["Copy"].waitForExistence(timeout: 3) else {
            XCTFail("\(name): no Copy in the edit menu; menu: \(menuItems())"); return ""
        }
        app.menuItems["Copy"].tap()
        step(1)
        let text = pasteboardText()
        log("\(name) copied: \(text.debugDescription)")
        return text
    }

    /// How blue the screen is in a box of points: the mean of blue minus red.
    /// UIKit's selection highlight is a blue tint over a page that is near
    /// white (or near black), so a selected box scores well above zero.
    func blueness(_ box: CGRect) -> Double {
        let image = XCUIScreen.main.screenshot().image
        guard let cg = image.cgImage else { return 0 }
        let scale = CGFloat(cg.width) / image.size.width
        let rect = CGRect(x: box.minX * scale, y: box.minY * scale, width: box.width * scale, height: box.height * scale).integral
        guard let crop = cg.cropping(to: rect) else { return 0 }
        let width = crop.width, height = crop.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let context = CGContext(data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        context?.draw(crop, in: CGRect(x: 0, y: 0, width: width, height: height))
        var total = 0.0
        for i in stride(from: 0, to: pixels.count, by: 4) { total += Double(pixels[i + 2]) - Double(pixels[i]) }
        return total / Double(width * height)
    }

    /// G3 reference: the edit menu iOS shows for a word selected in a stock
    /// text view (the test host's TextEditor).
    func systemMenu() -> [String] {
        let host = XCUIApplication(bundleIdentifier: "com.zvn.markie.spike.SpikeHost")
        host.launch()
        let text = host.textViews["reference-text"]
        guard text.waitForExistence(timeout: 10) else { XCTFail("the reference text view is missing"); return [] }
        // "edit" in "Reference text for the edit menu.": focus, then select it.
        let edit = text.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0)).withOffset(CGVector(dx: 92, dy: 20))
        edit.tap()
        step()
        edit.doubleTap()
        step()
        shot("G-3-0-system-menu")
        let items = host.menuItems.allElementsBoundByIndex.map { $0.label }
        host.terminate()
        return items
    }

    /// 1. A handle drag carries the selection across paragraphs in the rich editor.
    func testG1RichAcrossParagraphs() {
        open("selection.md")
        at(269, 280).press(forDuration: 1.0)  // "charlie", in the second paragraph
        step(); shot("G-1-1-rich-word")
        // The start handle, dragged up into the first paragraph.
        at(247, 261).press(forDuration: 0.3, thenDragTo: at(560, 221))
        step(); shot("G-1-2-rich-across-paragraphs")
        let copied = copySelection("rich across paragraphs")
        XCTAssertTrue(copied.contains("\n"), "rich: the selection spans two paragraphs: \(copied.debugDescription)")
        XCTAssertTrue(copied.hasSuffix("charlie"), "rich: the selection still ends after charlie: \(copied.debugDescription)")
        XCTAssertTrue(copied.contains("edit menu."), "rich: the selection starts in the first paragraph: \(copied.debugDescription)")
    }

    /// 1. The same in the Word view.
    func testG2WordAcrossParagraphs() {
        open("selection.docx")
        at(343, 303).press(forDuration: 1.0)
        step(); shot("G-2-1-word-word")
        at(317, 284).press(forDuration: 0.3, thenDragTo: at(343, 251))
        step(); shot("G-2-2-word-across-paragraphs")
        let copied = copySelection("word across paragraphs")
        XCTAssertTrue(copied.contains("\n"), "word: the selection spans two paragraphs: \(copied.debugDescription)")
    }

    /// 2. Markie's edit menu starts as iOS's does (Cut, Copy, Paste), and
    /// puts Look Up and Share on the first page, as the iPad spec asks. A
    /// stock text view puts Replace and AutoFill there instead, logged here
    /// for the record.
    func testG3MenuOrderMatchesIOS() {
        let system = systemMenu()
        log("system menu: \(system)")
        app.activate()
        open("selection.md")
        at(269, 280).press(forDuration: 1.0)
        step(); shot("G-3-1-markie-menu")
        let markie = menuItems()
        log("markie menu: \(markie)")
        XCTAssertEqual(Array(markie.prefix(3)), Array(system.prefix(3)), "Cut, Copy and Paste lead, as in iOS")
        XCTAssertTrue(markie.contains("Look Up"), "Look Up is on the first page: \(markie)")
        XCTAssertTrue(markie.contains("Share…"), "Share is on the first page: \(markie)")
    }

    /// 3. In Source, a tap that moves the caret clears UIKit's highlight of
    /// the old selection right away, not at the next edit.
    func testG4SourceHighlightClears() {
        open("selection.txt")
        at(600, 222).tap(); step()
        at(370, 142).press(forDuration: 1.0)
        step(); shot("G-4-1-source-selected")
        let word = CGRect(x: 356, y: 136, width: 30, height: 12)
        let selected = blueness(word)
        at(622, 222).tap()
        step(); shot("G-4-2-source-caret-moved")
        let cleared = blueness(word)
        log("source blueness: selected \(selected), after the tap \(cleared)")
        XCTAssertGreaterThan(selected, 12, "source: the word shows UIKit's highlight")
        XCTAssertLessThan(cleared, 4, "source: the highlight is gone once the caret moves")
    }

    /// 5. A selection drag held at the bottom edge scrolls the document and
    /// keeps extending the selection.
    func testG5AutoscrollWhileDragging() {
        open("selection.md")
        at(269, 280).press(forDuration: 1.0)
        step()
        // The start handle, pulled down past the end of the selection to the
        // bottom edge and held there.
        at(247, 261).press(forDuration: 0.3, thenDragTo: at(400, 1350), withVelocity: .slow, thenHoldForDuration: 4)
        step(); shot("G-5-1-autoscrolled")
        let copied = copySelection("autoscroll")
        XCTAssertTrue(copied.contains("Filler paragraph 20"), "the selection reached text that was below the screen: \(copied.suffix(80).debugDescription)")
    }

    /// 5. Double tap selects a word, triple tap its paragraph.
    func testG6DoubleAndTripleTap() {
        open("selection.md")
        at(318, 280).doubleTap()  // "delta"
        step(); shot("G-6-1-double-tap")
        XCTAssertEqual(copySelection("double tap"), "delta", "a double tap selects the word")
        app.windows.firstMatch.tap(withNumberOfTaps: 3, numberOfTouches: 1)
        step(); shot("G-6-2-triple-tap")
        let paragraph = copySelection("triple tap")
        XCTAssertTrue(paragraph.hasPrefix("Filler paragraph") && paragraph.hasSuffix("iPad."),
                      "a triple tap selects the paragraph: \(paragraph.debugDescription)")
    }

    /// 5. After a selection the keyboard types into it, and after a tap
    /// elsewhere it types at the new caret.
    func testG7KeyboardAfterSelection() {
        open("selection.md")
        at(269, 280).press(forDuration: 1.0)  // "charlie"
        step()
        app.typeText("CHARLIE")
        step(); shot("G-7-1-typed-over-selection")
        XCTAssertFalse(app.menuItems["Cut"].exists, "typing hides the edit menu")
        at(914, 349).tap()  // the end of the third paragraph
        step()
        app.typeText(" Tail")
        step(); shot("G-7-2-typed-at-caret")
        // Everything, as Command-A and Command-C copy it.
        UIPasteboard.general.string = ""
        var all = ""
        for _ in 0..<3 where all.isEmpty {
            app.typeKey("a", modifierFlags: .command)
            step(1)
            app.typeKey("c", modifierFlags: .command)
            step(1.5)
            all = pasteboardText()
        }
        log("keyboard after selection: \(all.prefix(400).debugDescription)")
        XCTAssertTrue(all.contains("alpha bravo CHARLIE delta"), "typing replaced the selected word")
        XCTAssertTrue(all.contains("under the finger. Tail"), "after a tap the keyboard types at the new caret")
    }

    /// 4. Dragging selected text out of Markie: the lift turns into a drag
    /// session that another app's drop target receives. The app is full
    /// screen, so gpui_ios's test drop target (GPUI_IOS_TEST_DROP_TARGET)
    /// stands in for Notes or Files: a plain UIDropInteraction, as another
    /// app has.
    func testG8DragTextOut() {
        guard let data = dataFolder else { return XCTFail("SPIKE_DOC is not set") }
        let out = data.appendingPathComponent("tmp/lane-g-drop.txt")
        try? FileManager.default.removeItem(at: out)
        app.launchEnvironment["GPUI_IOS_TEST_DROP_TARGET"] = out.path
        open("selection.md")
        at(269, 280).press(forDuration: 1.0)  // "charlie"
        step(); shot("G-8-1-selected")
        // A lift let go in place shows the edit menu again.
        at(269, 280).press(forDuration: 1.2)
        step()
        XCTAssertTrue(app.menuItems["Copy"].waitForExistence(timeout: 3), "a lift let go in place shows the edit menu: \(menuItems())")
        at(269, 280).press(forDuration: 1.2, thenDragTo: at(948, 620), withVelocity: .slow, thenHoldForDuration: 1.0)
        step(2); shot("G-8-2-dropped")
        let dropped = (try? String(contentsOf: out, encoding: .utf8)) ?? "(nothing)"
        log("drag out dropped: \(dropped.debugDescription)")
        XCTAssertEqual(dropped, "text:charlie", "the drop target received the selected text")
    }

    /// 4. Dragging a file out of Markie: a card in Recent lifts its
    /// file (GPUI's external drag payload), and the drop target receives the
    /// file itself.
    func testG9DragFileOut() {
        guard let data = dataFolder else { return XCTFail("SPIKE_DOC is not set") }
        let out = data.appendingPathComponent("tmp/lane-g-drop.txt")
        try? FileManager.default.removeItem(at: out)
        app.launchEnvironment["GPUI_IOS_TEST_DROP_TARGET"] = out.path
        open("selection.md")
        at(25, 190).tap()  // Recent, in the rail
        step(); shot("G-9-1-recent")
        at(180, 320).press(forDuration: 1.2, thenDragTo: at(948, 620), withVelocity: .slow, thenHoldForDuration: 1.0)
        step(2); shot("G-9-2-dropped")
        let dropped = (try? String(contentsOf: out, encoding: .utf8)) ?? "(nothing)"
        log("file drag out dropped: \(dropped.prefix(120).debugDescription)")
        XCTAssertTrue(dropped.hasPrefix("file:"), "the drop target received a file: \(dropped.prefix(120))")
    }
}

import XCTest

/// Lane C (ENG-9430): iOS text selection in the rich editor, the Word view and
/// the Source view. Each test opens one fixture from `ios/selection`, copied
/// next to SPIKE_DOC in the app's Documents/Markie folder, and saves a
/// screenshot per step to SPIKE_OUT with a `c-` prefix.
/// Coordinates are points on a 13-inch iPad Pro in portrait, with the title
/// bar below the status bar (lane A), which moves the document down 32 points.
extension MarkieSpikeTests {
    func open(_ file: String) {
        guard let doc = env["SPIKE_DOC"] else { return XCTFail("SPIKE_DOC is not set") }
        let folder = URL(fileURLWithPath: doc).deletingLastPathComponent()
        let path = folder.appendingPathComponent(file).path
        app.terminate()
        // Tests edit their fixture (G7 types over "charlie"), and in one
        // run of the whole suite nothing copies it fresh between tests.
        // scripts/ios-uitest-all.sh leaves clean copies in tmp; start from one.
        let clean = folder.deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("tmp/selection-fixtures").appendingPathComponent(file)
        if FileManager.default.fileExists(atPath: clean.path) {
            try? FileManager.default.removeItem(atPath: path)
            try? FileManager.default.copyItem(atPath: clean.path, toPath: path)
        }
        app.launchArguments = [path]
        app.launch()
        step(4)
    }

    func menuItems() -> [String] {
        app.menuItems.allElementsBoundByIndex.map { $0.label }
    }

    /// One view's selection checks. `word` is a point on a word; `handle` is
    /// the start handle's knob after the word is selected (the edit menu
    /// covers the end one), dragged to `extend`;
    /// `paste` is where the copied text goes; the scroll drags well away from
    /// the selection.
    func selectionChecks(_ name: String, focus: CGPoint? = nil, word: CGPoint, handle: CGPoint, extend: CGPoint, paste: CGPoint) {
        if let focus { at(focus.x, focus.y).tap(); step() }
        at(word.x, word.y).press(forDuration: 1.0)
        step(); shot("c-\(name)-1-long-press")
        log("\(name) long press menu: \(menuItems())")
        XCTAssertTrue(app.menuItems["Copy"].exists, "\(name): the edit menu offers Copy after a long press")

        at(handle.x, handle.y).press(forDuration: 0.3, thenDragTo: at(extend.x, extend.y))
        step(); shot("c-\(name)-2-handle-drag")
        log("\(name) after handle drag menu: \(menuItems())")

        XCTAssertTrue(app.menuItems["Copy"].exists, "\(name): the edit menu offers Copy after a handle drag")
        if app.menuItems["Copy"].exists { app.menuItems["Copy"].tap() }
        step()
        at(paste.x, paste.y).tap()
        step()
        at(paste.x, paste.y).tap()
        step(); shot("c-\(name)-3-caret-menu")
        log("\(name) caret menu: \(menuItems())")
        XCTAssertTrue(app.menuItems["Paste"].exists, "\(name): a tap on the caret offers Paste")
        if app.menuItems["Paste"].exists { app.menuItems["Paste"].tap() }
        step(); shot("c-\(name)-4-pasted")

        at(600, 900).press(forDuration: 0.05, thenDragTo: at(600, 400))
        step(); shot("c-\(name)-5-scrolled")
    }

    func testC1Rich() {
        open("selection.md")
        selectionChecks("rich", word: CGPoint(x: 269, y: 280), handle: CGPoint(x: 247, y: 261),
                        extend: CGPoint(x: 160, y: 261), paste: CGPoint(x: 914, y: 349))
    }

    func testC2Source() {
        open("selection.txt")
        selectionChecks("source", focus: CGPoint(x: 600, y: 222), word: CGPoint(x: 370, y: 142),
                        handle: CGPoint(x: 353, y: 124), extend: CGPoint(x: 182, y: 124), paste: CGPoint(x: 622, y: 222))
    }

    func testC3Word() {
        open("selection.docx")
        selectionChecks("word", word: CGPoint(x: 343, y: 303), handle: CGPoint(x: 317, y: 284),
                        extend: CGPoint(x: 233, y: 284), paste: CGPoint(x: 367, y: 269))
    }
}

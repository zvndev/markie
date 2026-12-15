import SQLite3
import XCTest

/// iPad lane H (ENG-9447): the editors audit (docs/rust-port/AUDIT-EDITORS.md)
/// walked on the simulator. `scripts/ios-uitest-editors.sh` copies the
/// fixtures in `ios/editors` fresh into Documents/Markie before each test.
/// Screenshots are named `h-<test>-<step>`; the ones that prove a fix are
/// `H-<n>-…` and are kept in docs/rust-port/ipad.
/// Coordinates are points on a 13-inch iPad Pro in portrait (1032 x 1376).
extension MarkieSpikeTests {
    func key(_ k: String, _ modifiers: XCUIElement.KeyModifierFlags = []) {
        app.typeKey(k, modifierFlags: modifiers)
    }

    func key(_ k: XCUIKeyboardKey, _ modifiers: XCUIElement.KeyModifierFlags = [], times: Int = 1) {
        for _ in 0..<times { app.typeKey(k, modifierFlags: modifiers) }
    }

    /// A fixture's path in Markie's Documents/Markie folder.
    func fixture(_ name: String) -> URL? {
        guard let doc = env["SPIKE_DOC"] else { return nil }
        return URL(fileURLWithPath: doc).deletingLastPathComponent().appendingPathComponent(name)
    }

    func fileText(_ name: String) -> String {
        guard let url = fixture(name) else { return "" }
        return (try? String(contentsOf: url, encoding: .utf8)) ?? ""
    }

    /// What Command-C copies now.
    func copied() -> String {
        UIPasteboard.general.string = ""
        var text = ""
        for _ in 0..<3 where text.isEmpty {
            key("c", .command)
            step(1.5)
            text = UIPasteboard.general.string ?? ""
        }
        return text
    }

    /// Everything the focused editor holds, as Command-A and Command-C copy it.
    func copyAll() -> String {
        UIPasteboard.general.string = ""
        var all = ""
        for _ in 0..<3 where all.isEmpty {
            key("a", .command)
            step(1)
            key("c", .command)
            step(1.5)
            all = UIPasteboard.general.string ?? ""
        }
        return all
    }

    /// Source mode: the mode keys, find, table formatting, the line keys and
    /// Markdown's Enter and Backspace (rows 7.1 to 7.3, 7.19 to 7.30).
    func testHSourceKeys() {
        open("editors.md")
        at(668, 240).tap()  // the end of the first paragraph
        step()
        key("2", .command)
        step(2); shot("h-src-1-source")
        key("3", .command)
        step(2); shot("h-src-2-split")
        key("2", .command)
        step(2)
        key("f", .command)
        step(); app.typeText("bullet")
        step(); shot("h-src-3-find")
        key("f", [.command, .alternate])
        step(); shot("h-src-4-replace")
        // XCUITest cannot send Escape on the iPad simulator: the bar's ×.
        at(940, 140).tap()
        step()
        at(400, 210).tap()  // back in the text, line 3
        step()
        // ⌥⌘G goes to line 9, the first bullet.
        key("g", [.command, .alternate])
        step(); app.typeText("9")
        enter()
        step(); shot("h-src-5-goto-line")
        key(.rightArrow, .command)
        // Enter continues the list.
        enter(); app.typeText("Third bullet")
        step(); shot("h-src-6-continue-list")
        // ⌥↑ moves the line up; ⇧⌥↓ copies it down.
        key(.upArrow, .option)
        step(); shot("h-src-7-move-line")
        key(.downArrow, [.option, .shift])
        step(); shot("h-src-8-copy-line")
        // ⇧⌘K deletes the copy.
        key("k", [.command, .shift])
        step(); shot("h-src-9-delete-line")
        // ⌘D selects the word, then the next match.
        key("d", .command)
        key("d", .command)
        step(); shot("h-src-10-cmd-d")
        key(.rightArrow)
        // ⌥⌘T formats tables.
        key("t", [.command, .alternate])
        step(); shot("h-src-11-format-tables")
        let source = copyAll()
        log("source after keys: \(source.debugDescription)")
        key("1", .command)
        step(2); shot("h-src-12-rich-again")
    }

    /// Return, typed as the on-screen keyboard types it. XCUITest's
    /// typeKey(.return) never reaches the app on the iPad simulator (no press,
    /// no text; a real HID Return from idb does arrive as a press).
    func enter() { app.typeText("\n") }

    /// Probe: leaves Source's Go to Line strip open with "9" typed, for a
    /// hardware Return sent with idb afterwards.
    func testHProbeGoto() throws {
        // A manual probe, run with H_PROBE set; the whole suite skips it.
        guard env["H_PROBE"] != nil else { throw XCTSkip("a manual probe: set H_PROBE to run it") }
        open("editors.md")
        at(668, 240).tap()
        step()
        key("2", .command)
        step(2)
        at(400, 210).tap()
        step()
        key("g", [.command, .alternate])
        step(); app.typeText("9")
        step(); shot("h-probe-goto")
        if env["H_PROBE_KEYS"] != nil {
            app.typeText("\n")
            step(); shot("h-probe-2-went")
            key(.rightArrow, .command)
            step(); app.typeText("X")
            step(); shot("h-probe-3-cmd-right")
            app.typeText("\n")
            step(); app.typeText("Y")
            step(); shot("h-probe-4-return")
        }
    }

    /// Probe: leaves a new, empty list item ("- ") after line 9 in Source,
    /// for a Backspace sent with idb afterwards, or the on-screen one with
    /// H_PROBE_SOFT_DELETE.
    func testHProbeMarkup() throws {
        // A manual probe, run with H_PROBE set; the whole suite skips it.
        guard env["H_PROBE"] != nil else { throw XCTSkip("a manual probe: set H_PROBE to run it") }
        open("editors.md")
        at(668, 240).tap()
        step()
        key("2", .command)
        step(2)
        at(400, 210).tap()
        step()
        key("g", [.command, .alternate])
        step(); app.typeText("9")
        enter()
        step()
        key(.rightArrow, .command)
        enter()
        step(); shot("h-probe-markup-1")
        if env["H_PROBE_SOFT_DELETE"] != nil {
            app.typeText("\u{8}")
            step(); shot("h-probe-markup-2-soft-delete")
        }
    }

    /// View mode: the rail, the statistics panel, zoom and page width, the
    /// formatting toolbar, the picture, math, History (rows 8.1 to 8.6, 13.2).
    func testHRichWalk() {
        open("editors.md")
        at(668, 240).tap()
        step()
        shot("h-rich-1-open")
        key("i", [.command, .shift])
        step(); shot("h-rich-2-stats")
        key("i", [.command, .shift])
        step()
        key("=", .command)
        key("=", .command)
        step(); shot("h-rich-3-zoomed")
        key("0", .command)
        step()
        key("]", [.command, .option])
        step(); shot("h-rich-4-page-wider")
        key("[", [.command, .option])
        step()
        at(232, 240).doubleTap()  // "first"
        step()
        at(453, 90).tap()          // B on the toolbar
        step(); shot("h-rich-5-bold")
        key("z", .command)
        step(); shot("h-rich-6-undone")
        // Down to the math, the code and the picture.
        at(600, 900).press(forDuration: 0.05, thenDragTo: at(600, 250))
        step(2); shot("h-rich-7-scrolled")
        at(600, 900).press(forDuration: 0.05, thenDragTo: at(600, 450))
        step(2); shot("h-rich-8-bottom")
        key("y", [.command, .option])
        step(2); shot("h-rich-9-history")
    }

    /// The CSV table (7.10 to 7.17, 7b).
    func testHCsvWalk() {
        open("editors.csv")
        step(); shot("h-csv-1-open")
        at(300, 200).tap()
        step(); shot("h-csv-2-cell")
        key(.downArrow)
        key(.rightArrow)
        step(); shot("h-csv-3-arrows")
        // A hardware key starts editing the cell; Return keeps it.
        key("7"); key("7")
        step(); shot("h-csv-4-editing")
        enter()
        step(); shot("h-csv-5-edited")
        key("z", .command)
        step(); shot("h-csv-6-undone")
        // By finger alone: a double tap edits the cell, with the keyboard.
        at(235, 222).doubleTap()
        step(2); shot("h-csv-7-double-tap")
        // Rows, columns, copy (7.15, 7.16).
        at(530, 92).tap()  // + Row
        step(); shot("h-csv-8-row-added")
        key("z", .command)
        step()
    }

    /// A point from the environment (TEST_RUNNER_<name>="x,y"), or a default.
    func point(_ name: String, _ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        let parts = (env[name] ?? "").split(separator: ",").compactMap { Double($0) }
        return parts.count == 2 ? at(CGFloat(parts[0]), CGFloat(parts[1])) : at(x, y)
    }

    /// H3 (8.1, 8.15): a finger drags a picture's corner to resize it, as
    /// the pointer does on the Mac, and the width is written as <img width>.
    func testH3ImageCornerTakesAFinger() {
        open("editors.md")
        at(668, 240).tap()
        step()
        point("H_KEYBOARD_HIDE", 1001, 1331).tap()  // the keyboard's hide key
        step()
        at(600, 1000).press(forDuration: 0.05, thenDragTo: at(600, 200))
        step(2); shot("h3-1-bottom")
        point("H3_PICTURE", 278, 978).tap()
        step(); shot("h3-2-selected")
        let corner = point("H3_CORNER", 392, 1050)
        corner.press(forDuration: 0.1, thenDragTo: corner.withOffset(CGVector(dx: 120, dy: 0)))
        step(3); shot("H-3-image-resized")
        let text = fileText("editors.md")
        log("H3: \(text.suffix(160).debugDescription)")
        XCTAssertTrue(text.contains("<img") && text.contains("width="), "the corner's finger drag wrote the picture's width: \(text.suffix(160).debugDescription)")
    }

    /// H4 (7.12, 7.18): a finger drags a column's edge to resize it, as the
    /// pointer does on the Mac. Column A grows over where B was.
    func testH4CsvColumnTakesAFinger() {
        open("editors.csv")
        step(2)
        let cell = point("H4_CELL", 235, 198)  // B2, "Blue"
        // The first taps after opening may only focus the table.
        var before = ""
        for _ in 0..<3 where !before.contains("Blue") {
            cell.tap()
            step()
            key(.rightArrow)
            key(.leftArrow)
            step()
            before = copied()
        }
        log("H4 before: \(before.debugDescription)")
        let edge = point("H4_EDGE", 200, 150)  // between the letters A and B
        edge.press(forDuration: 0.1, thenDragTo: edge.withOffset(CGVector(dx: 150, dy: 0)))
        step(); shot("H-4-csv-column-resized")
        var after = ""
        for _ in 0..<3 where after.isEmpty {
            cell.tap()
            step()
            after = copied()
        }
        log("H4 after: \(after.debugDescription)")
        XCTAssertTrue(before.contains("Blue"), "the cell was B2 before: \(before.debugDescription)")
        XCTAssertTrue(after.contains("Ada Example"), "column A grew over B: \(after.debugDescription)")
    }

    /// Autosave and an outside change (9.1, 9.3).
    func testHSaveWalk() {
        open("editors.md")
        at(668, 240).tap()
        step()
        app.typeText(" Typed on iPad.")
        step(3)
        let saved = fileText("editors.md")
        log("autosaved: \(saved.contains("Typed on iPad."))")
        XCTAssertTrue(saved.contains("Typed on iPad."), "autosave wrote the typing within 3 s")
        // Another app changes the file.
        if let url = fixture("editors.md") {
            try? (saved + "\nA line written by another app.\n").write(to: url, atomically: true, encoding: .utf8)
        }
        step(4); shot("h-save-1-outside-change")
        at(668, 240).tap()
        app.typeText(" Mine.")
        if let url = fixture("editors.md") {
            try? (saved + "\nAnother outside line.\n").write(to: url, atomically: true, encoding: .utf8)
        }
        step(4); shot("h-save-2-both-changed")
    }

    /// A setting Markie keeps in its registry, read only.
    func setting(_ key: String) -> String? {
        guard let data = dataFolder else { return nil }
        let path = data.appendingPathComponent("Library/Application Support/Markie RS/registry.db").path
        var db: OpaquePointer?
        guard sqlite3_open_v2(path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK else { return nil }
        defer { sqlite3_close(db) }
        var statement: OpaquePointer?
        guard sqlite3_prepare_v2(db, "select value from rs_settings where key = ?", -1, &statement, nil) == SQLITE_OK else { return nil }
        defer { sqlite3_finalize(statement) }
        sqlite3_bind_text(statement, 1, key, -1, unsafeBitCast(-1, to: sqlite3_destructor_type.self))
        guard sqlite3_step(statement) == SQLITE_ROW, let text = sqlite3_column_text(statement, 0) else { return nil }
        return String(cString: text)
    }

    /// H1 (9.4): leaving the app writes what autosave still owes. iOS
    /// suspends a backgrounded app, autosave's timer with it, and can end it
    /// later without a word. The file must hold the typing as soon as the
    /// user leaves, well before autosave's one-second wait runs out.
    func testH1SavesOnLeaving() {
        open("editors.md")
        at(668, 240).tap()
        step()
        app.typeText(" Saved on leaving.")
        let typed = Date()
        XCUIDevice.shared.press(.home)
        Thread.sleep(forTimeInterval: 0.1)
        let read = Date().timeIntervalSince(typed)
        let text = fileText("editors.md")
        log("H1: file read \(read) s after the typing")
        XCTAssertLessThan(read, 0.9, "the file was read before autosave's one-second wait ran out, so only leaving could have saved")
        XCTAssertTrue(text.contains("Saved on leaving."), "leaving the app saved the typing: \(text.prefix(120).debugDescription)")
        app.terminate()
        open("editors.md")
        shot("H-1-saved-on-leaving")
    }

    /// H2 (8.6): a two-finger pinch zooms the document, as a trackpad pinch
    /// does on the Mac.
    func testH2PinchZooms() {
        open("editors.md")
        key("0", .command)
        step()
        // A Markdown document keeps its own zoom: "appearance:<path>" = "<zoom> <width>".
        func zoom() -> Double { Double((setting("appearance:" + (fixture("editors.md")?.path ?? "")) ?? "1").split(separator: " ").first ?? "1") ?? 1 }
        let before = zoom()
        app.pinch(withScale: 3.0, velocity: 1.0)
        step(2); shot("H-2-pinched-out")
        let after = zoom()
        log("H2: zoom \(before) -> \(after)")
        XCTAssertGreaterThan(after, before, "pinching out zoomed in")
        // XCUITest's pinch-in reaches no UIPinchGestureRecognizer on the
        // simulator (no gesture arrives at all), so only the way out is
        // asserted. The ratio math for both ways is in pinch_support's tests.
        app.pinch(withScale: 0.33, velocity: -1.0)
        step(2)
        log("H2: pinched in to \(zoom())")
        key("0", .command)
        step()
    }

    /// H5 (7.24, 7.2): Return in Source's Go to Line field goes to the line,
    /// and types no line break into the document, from the on-screen
    /// keyboard's Return as from a hardware one.
    func testH5ReturnInAField() {
        open("editors.md")
        at(668, 240).tap()
        step()
        key("2", .command)
        step(2)
        at(400, 210).tap()
        step()
        key("g", [.command, .alternate])
        step(); app.typeText("9")
        enter()
        step()
        // ⌘→ reaches the end of line 9; Return there continues the list.
        key(.rightArrow, .command)
        enter()
        app.typeText("Y")
        step(); shot("H-5-went-to-line")
        let all = copyAll()
        log("H5: \(all.prefix(200).debugDescription)")
        XCTAssertTrue(all.contains("tasks\n\n- A bullet item\n- Y\n- Another"), "Return in the field went to line 9 and typed nothing; Return in the text continued the list: \(all.prefix(200).debugDescription)")
        key("1", .command)
        step()
    }
    /// H6 (7.27, the key table): Source takes the Mac's editing keys on an
    /// iPad keyboard: ⌥⇧← selects by word, ⌘← and ⌘→ go to the line's ends,
    /// ⌘Z undoes. Before, iOS had the Control set (⌃←, ⌃Z). XCUITest's ⌫
    /// never reaches the app, so ⌥⌫ and ⌘⌫ are left to the binding tables.
    func testH6MacKeysInSource() {
        open("editors.md")
        at(668, 240).tap()
        step()
        key("2", .command)
        step(2)
        at(400, 179).tap()  // line 3
        step()
        key(.rightArrow, .command)          // its end: "...spell check marks."
        key(.leftArrow, [.option, .shift])  // word by word, back over "marks."
        key(.leftArrow, [.option, .shift])
        app.typeText("dots")
        key(.leftArrow, .command)           // the line start
        app.typeText("Start: ")
        key(.rightArrow, .command)          // the line end
        app.typeText(" end")
        step(); shot("H-6-mac-keys-in-source")
        let edited = copyAll()
        log("H6 edited: \(edited.prefix(200).debugDescription)")
        XCTAssertTrue(edited.contains("\n\nStart: The first paragraph"), "⌘← reached the line start: \(edited.prefix(200).debugDescription)")
        XCTAssertFalse(edited.contains("marks."), "⌥⇧← selected by word: \(edited.prefix(200).debugDescription)")
        XCTAssertTrue(edited.contains("dots end\n\nA second paragraph"), "⌘→ reached the line end: \(edited.prefix(200).debugDescription)")
        key(.rightArrow)
        for _ in 0..<12 { key("z", .command) }
        step()
        let undone = copyAll()
        log("H6 undone: \(undone.prefix(200).debugDescription)")
        XCTAssertFalse(undone.contains("Start: "), "⌘Z undid the edits: \(undone.prefix(200).debugDescription)")
        key("1", .command)
        step()
    }

    /// H7 (7.29, the key table): the on-screen keyboard's Delete and Tab are
    /// the Backspace and Tab keys, as on the Mac, so ⌫ after list markup
    /// removes a level and Tab indents instead of typing a tab character.
    func testH7OnScreenDeleteAndTab() {
        open("editors.md")
        at(668, 240).tap()
        step()
        key("2", .command)
        step(2)
        at(400, 210).tap()
        step()
        key("g", [.command, .alternate])
        step(); app.typeText("9")
        enter()
        step()
        key(.rightArrow, .command)
        enter()                   // "- " on a new line
        app.typeText("\u{8}")     // removes the marker, leaving the indent
        app.typeText("Plain")
        app.typeText("\t")        // the Tab key: GPUI Kit indents
        app.typeText("X")
        step(); shot("H-7-on-screen-delete-and-tab")
        let all = copyAll()
        log("H7: \(all.prefix(260).debugDescription)")
        XCTAssertTrue(all.contains("- A bullet item\n  Plain"), "Delete after the new item's marker removed one level: \(all.prefix(260).debugDescription)")
        XCTAssertFalse(all.contains("\t"), "Tab typed no tab character: \(all.prefix(260).debugDescription)")
        key("1", .command)
        step()
    }

    /// Large files (scripts/ios-perf-large.sh): opens H_PERF_FILE with
    /// MARKIE_RS_PERF on, then types, selects and scrolls. Markie writes its
    /// perf events to tmp/markie-perf.log and gpui_ios times each typed
    /// character in tmp/gpui-ios-trace.log; the script reads both. The wall
    /// clock lines here include XCUITest's own wait for the app to settle.
    func testHPerf() throws {
        // Run by scripts/ios-perf-large.sh only; the whole suite skips it.
        guard let name = env["H_PERF_FILE"], !name.isEmpty, let path = fixture(name)?.path, let data = dataFolder else {
            throw XCTSkip("H_PERF_FILE is not set (scripts/ios-perf-large.sh sets it)")
        }
        let perf = data.appendingPathComponent("tmp/markie-perf.log")
        try? FileManager.default.removeItem(at: perf)
        try? FileManager.default.removeItem(at: data.appendingPathComponent("tmp/gpui-ios-trace.log"))
        app.terminate()
        app.launchEnvironment["MARKIE_RS_PERF"] = "1"
        app.launchEnvironment["MARKIE_IOS_TRACE"] = "1"
        app.launchArguments = [path]
        let launched = Date()
        app.launch()
        var opened = false
        while !opened && Date().timeIntervalSince(launched) < 180 {
            step(0.5)
            opened = ((try? String(contentsOf: perf, encoding: .utf8)) ?? "").contains("\"event\":\"open\"")
        }
        log("perf \(name): open seen \(opened) after \(Date().timeIntervalSince(launched)) s")
        step(2); shot("h-perf-\(name)-1-open")
        at(668, 240).tap()
        step()
        func timed(_ label: String, _ body: () -> Void) {
            let t = Date(); body(); log("perf \(name): \(label) \(String(format: "%.0f", Date().timeIntervalSince(t) * 1000)) ms")
        }
        // A .docx opens read-only: nothing takes typing.
        let typing = !name.hasSuffix(".docx")
        if typing { timed("type 10 characters") { for c in "abcdefghij" { app.typeText(String(c)) } } }
        timed("shift-down 10 lines") { key(.downArrow, .shift, times: 10) }
        timed("select all") { key("a", .command) }
        key(.leftArrow)
        timed("swipe up 3 times") { for _ in 0..<3 { app.swipeUp(velocity: .fast) } }
        step(); shot("h-perf-\(name)-2-scrolled")
        timed("command-down to the end") { key(.downArrow, .command) }
        if typing { timed("type 10 characters at the end") { for c in "klmnopqrst" { app.typeText(String(c)) } } }
        step(); shot("h-perf-\(name)-3-end")
        if typing { for _ in 0..<20 { key("z", .command) } }
        step(2)
    }
}

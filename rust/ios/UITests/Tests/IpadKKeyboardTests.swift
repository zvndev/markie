import Vision
import XCTest

/// iPad lane K (ENG-9510): the on-screen keyboard and the iPad's words.
/// Drives the installed Markie RS with real touches and saves a screenshot
/// after each step to SPIKE_OUT, named `K-<test>-<step>`.
/// Coordinates are points on a 13-inch iPad Pro in portrait (1032 x 1376).
///
/// GPUI draws no accessibility tree, so these tests read two things instead:
/// - the GPUI trace (`MARKIE_IOS_TRACE`), where the window logs the keyboard
///   it lays out above ("keyboard overlap A -> B") and, while the keyboard is
///   up, where the caret is against the visible text ("caret check: ...");
/// - the screen, through Vision's text recognition.
///
/// Each launch sets `MARKIE_RS_IOS_HARDWARE_KEYBOARD` (a debug-build stand-in
/// for `GCKeyboard.coalesced`), so the tests never depend on, or change, the
/// simulator's own hardware keyboard setting.
final class IpadKKeyboardTests: XCTestCase {
    let env = ProcessInfo.processInfo.environment
    lazy var app = XCUIApplication(bundleIdentifier: "com.zvn.markie.rs.ipadspike")

    override func setUp() { continueAfterFailure = true }

    // MARK: Helpers

    func shot(_ name: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let data = XCUIScreen.main.screenshot().pngRepresentation
        try? data.write(to: URL(fileURLWithPath: out).appendingPathComponent("K-\(name).png"))
    }

    func log(_ line: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let url = URL(fileURLWithPath: out).appendingPathComponent("lane-k.log")
        let text = line + "\n"
        if let handle = try? FileHandle(forWritingTo: url) {
            handle.seekToEndOfFile(); handle.write(text.data(using: .utf8)!); try? handle.close()
        } else {
            try? text.write(to: url, atomically: true, encoding: .utf8)
        }
    }

    func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    func step(_ seconds: Double = 1.5) { Thread.sleep(forTimeInterval: seconds) }

    /// The app's data folder (`xcrun simctl get_app_container ... data`).
    var simData: URL? { env["SIM_DATA"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) } }

    var trace: URL? { simData?.appendingPathComponent("tmp/gpui-ios-trace.log") }

    /// A long Markdown document of made-up lines, written fresh for each test.
    @discardableResult
    func fixture() -> String? {
        guard let folder = simData?.appendingPathComponent("Documents/Markie") else { return nil }
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var lines = ["# Keyboard test K", "", "A paragraph with **bold words** for the source check.", ""]
        for n in 1...150 { lines.append(String(format: "Line %03d of the keyboard test.", n)); lines.append("") }
        lines.append("The last line of the keyboard test.")
        let url = folder.appendingPathComponent("keyboard-k.md")
        try? (lines.joined(separator: "\n") + "\n").write(to: url, atomically: true, encoding: .utf8)
        return url.path
    }

    /// Quits Markie and removes its library (lane I's `freshLibrary`), so
    /// the next launch is a first launch. The documents themselves stay.
    func freshLibrary() {
        app.terminate()
        if let support = simData?.appendingPathComponent("Library/Application Support/Markie RS") {
            try? FileManager.default.removeItem(at: support)
        }
    }

    func launch(_ args: [String], hardwareKeyboard: Bool = false) {
        app.terminate()
        if let trace { try? FileManager.default.removeItem(at: trace) }
        app.launchArguments = args
        app.launchEnvironment = [
            "MARKIE_IOS_TRACE": "1",
            "MARKIE_RS_IOS_HARDWARE_KEYBOARD": hardwareKeyboard ? "1" : "0",
        ]
        app.launch()
        step(4)
    }

    func traceLines() -> [String] {
        guard let trace, let text = try? String(contentsOf: trace, encoding: .utf8) else { return [] }
        return text.split(separator: "\n").map(String.init)
    }

    /// The numbers in a trace line, in order ("450..478" is two).
    func numbers(_ line: Substring) -> [CGFloat] {
        let text = String(line)
        let pattern = try! NSRegularExpression(pattern: "-?[0-9]+(?:\\.[0-9]+)?")
        return pattern.matches(in: text, range: NSRange(text.startIndex..., in: text)).compactMap {
            Range($0.range, in: text).flatMap { Double(text[$0]) }.map { CGFloat($0) }
        }
    }

    /// How much of the window the keyboard covers now, in points: the last
    /// "keyboard overlap A -> B" in the trace, or 0 if it never came up.
    func overlap() -> CGFloat {
        guard let line = traceLines().last(where: { $0.hasPrefix("keyboard overlap ") }),
              let arrow = line.range(of: "->") else { return 0 }
        return numbers(line[arrow.upperBound...]).first ?? 0
    }

    struct CaretCheck { let caretTop, caretBottom, textTop, textBottom, keyboard: CGFloat }

    /// The window's last look at the caret while the keyboard was up.
    func lastCaretCheck() -> CaretCheck? {
        guard let line = traceLines().last(where: { $0.hasPrefix("caret check: ") }) else { return nil }
        let n = numbers(line.dropFirst("caret check: ".count))
        guard n.count >= 5 else { return nil }
        // "caret A..B, text C..D, keyboard E, owed F, scroll G".
        return CaretCheck(caretTop: n[0], caretBottom: n[1], textTop: n[2], textBottom: n[3], keyboard: n[4])
    }

    struct Seen { let text: String; let frame: CGRect }

    /// The text on screen, with frames in points, read by Vision.
    func read(_ name: String? = nil) -> [Seen] {
        let screenshot = XCUIScreen.main.screenshot()
        guard let cg = screenshot.image.cgImage else { return [] }
        let size = screenshot.image.size
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = false
        do {
            try VNImageRequestHandler(cgImage: cg, options: [:]).perform([request])
        } catch {
            log("Vision failed: \(error)")
            return []
        }
        let seen = (request.results ?? []).compactMap { observation -> Seen? in
            guard let text = observation.topCandidates(1).first?.string else { return nil }
            let box = observation.boundingBox
            return Seen(text: text, frame: CGRect(x: box.minX * size.width, y: (1 - box.maxY) * size.height,
                                                  width: box.width * size.width, height: box.height * size.height))
        }
        if let name { log("\(name) reads: \(seen.map { "\($0.text) @\(Int($0.frame.midX)),\(Int($0.frame.midY))" })") }
        return seen
    }

    func find(_ text: String, in seen: [Seen]) -> Seen? {
        seen.first { $0.text.localizedCaseInsensitiveContains(text) }
    }

    /// Taps a label that reads exactly `text`, or `fallback` if Vision does
    /// not find one.
    func tapText(_ text: String, fallback: (CGFloat, CGFloat)) {
        if let hit = read().first(where: { $0.text.trimmingCharacters(in: .whitespaces).caseInsensitiveCompare(text) == .orderedSame }) {
            at(hit.frame.midX, hit.frame.midY).tap()
        } else {
            log("\(text) not read on screen; tapping \(fallback)")
            at(fallback.0, fallback.1).tap()
        }
    }

    /// Skips the first-run welcome if a fresh library shows it.
    func skipWelcome() {
        if let skip = find("Skip for now", in: read()) {
            at(skip.frame.midX, skip.frame.midY).tap()
            step()
        }
    }

    var screenHeight: CGFloat { XCUIScreen.main.screenshot().image.size.height }

    /// A shortcut as a hardware keyboard sends it: Command goes down as its
    /// own key first. XCUITest's one-press form (`typeKey("f", .command)`)
    /// never reaches the app for some keys on the iPad simulator (⌘F, ⌘E),
    /// whatever has the focus; a real keyboard always presses Command first.
    func command(_ key: String) {
        XCUIElement.perform(withKeyModifiers: .command) { app.typeKey(key, modifierFlags: []) }
    }

    /// Whether the trace shows GPUI handling the key, as "key down ... key: "f" ... handled true".
    func handled(_ key: String) -> Bool {
        traceLines().contains { $0.hasPrefix("key down") && $0.contains("platform: true") && $0.contains("key: \"\(key)\"") && $0.hasSuffix("handled true") }
    }

    // MARK: Tests

    /// 1. Opening a document raises no keyboard; tapping into the text does.
    func testK1OpenRaisesNoKeyboardTapDoes() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        shot("1-0-open-no-keyboard")
        log("K1 open: overlap \(overlap()), keyboards \(app.keyboards.count)")
        XCTAssertEqual(overlap(), 0, "opening a document leaves the on-screen keyboard down")
        XCTAssertEqual(app.keyboards.count, 0, "no keyboard shows")
        XCTAssertNotNil(find("Line 001", in: read("K1 open")), "the document is open")

        at(500, 400).tap()
        step(2)
        shot("1-1-tap-raises-keyboard")
        log("K1 tap: overlap \(overlap()), keyboards \(app.keyboards.count)")
        XCTAssertGreaterThan(overlap(), 100, "a tap in the text raises the on-screen keyboard")
        XCTAssertGreaterThan(app.keyboards.count, 0, "the keyboard shows")
    }

    /// 1b. A tap in the gap under a heading puts the caret on the nearer
    /// block, so it raises the keyboard too (lane B's B4 taps there). A tap
    /// on the toolbar's empty end keeps it down.
    func testK11TapBetweenBlocksRaisesKeyboard() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        let seen = read("K11 open")
        guard let heading = find("Keyboard test K", in: seen), let paragraph = find("A paragraph with", in: seen) else {
            return XCTFail("the heading and the first paragraph were not read on screen")
        }
        at(1000, 90).tap()
        step(2)
        log("K11 toolbar tap: overlap \(overlap())")
        XCTAssertEqual(overlap(), 0, "a tap on the toolbar's empty end leaves the keyboard down")

        let gap = heading.frame.maxY + (paragraph.frame.minY - heading.frame.maxY) * 0.4
        log("K11 gap tap at y \(Int(gap)), heading \(Int(heading.frame.minY))..\(Int(heading.frame.maxY)), paragraph from \(Int(paragraph.frame.minY))")
        at(heading.frame.minX + 300, gap).tap()
        step(2)
        shot("11-1-gap-tap-raises-keyboard")
        log("K11 gap tap: overlap \(overlap()), keyboards \(app.keyboards.count)")
        XCTAssertGreaterThan(overlap(), 100, "a tap between the heading and the paragraph raises the keyboard")
    }

    /// 2. The first-run welcome document on a fresh library raises no keyboard either.
    func testK2WelcomeRaisesNoKeyboard() throws {
        freshLibrary()
        launch([])
        shot("2-0-first-launch")
        log("K2 first launch: overlap \(overlap())")
        XCTAssertEqual(overlap(), 0, "the first-run welcome leaves the on-screen keyboard down")
        skipWelcome()
        shot("2-1-welcome-document")
        XCTAssertEqual(overlap(), 0, "the welcome document leaves the on-screen keyboard down")
    }

    /// 3. With the keyboard up, the rail's foot sits above it and the Account
    /// button opens the account.
    func testK3AccountHittableAboveKeyboard() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        at(500, 400).tap()
        step(2)
        let covered = overlap()
        XCTAssertGreaterThan(covered, 100, "the keyboard is up")
        shot("3-0-keyboard-up")
        // The Account button is the last in the rail, 27 points over its foot.
        let y = screenHeight - covered - 27
        log("K3 keyboard covers \(covered); tapping Account at y \(y)")
        at(25, y).tap()
        step(2)
        shot("3-1-account")
        let seen = read("K3 account")
        let account = ["Sign in", "password", "Markie Cloud", "Sign out"].first { find($0, in: seen) != nil }
        XCTAssertNotNil(account, "the Account button above the keyboard opened the account")
    }

    /// 4. Typing at the end of a long document keeps the caret above the keyboard.
    func testK4CaretStaysAboveKeyboard() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        // To the end of the document, without raising the keyboard.
        for _ in 0..<8 { at(600, 1000).press(forDuration: 0.05, thenDragTo: at(600, 150), withVelocity: .fast, thenHoldForDuration: 0) }
        step(2)
        shot("4-0-end-of-document")
        let last = find("The last line", in: read("K4 end"))
        XCTAssertNotNil(last, "the end of the document is on screen")
        // Tap after the last line, low on the screen, where the keyboard will come up.
        let tapY = last.map { $0.frame.midY } ?? 1250
        at(min((last?.frame.maxX ?? 400) + 40, 900), tapY).tap()
        step(2)
        let covered = overlap()
        XCTAssertGreaterThan(covered, 100, "the keyboard is up")
        if let check = lastCaretCheck() {
            log("K4 after tap: \(check)")
            XCTAssertLessThanOrEqual(check.caretBottom, check.textBottom + 1, "the caret moved above the keyboard")
        } else { XCTFail("no caret check in the trace") }
        shot("4-1-caret-revealed")

        for n in 1...12 { app.typeText("\nTyped line \(n)") }
        step(2)
        shot("4-2-typed-above-keyboard")
        if let check = lastCaretCheck() {
            log("K4 after typing: \(check)")
            XCTAssertLessThanOrEqual(check.caretBottom, check.textBottom + 1, "the caret stays above the keyboard while typing")
            XCTAssertGreaterThan(check.caretTop, check.textTop - 1, "the caret is in the visible text")
        } else { XCTFail("no caret check in the trace") }
        let typed = find("Typed line 12", in: read("K4 typed"))
        XCTAssertNotNil(typed, "the last typed line shows")
        if let typed {
            XCTAssertLessThan(typed.frame.maxY, screenHeight - overlap(), "the last typed line is above the keyboard")
        }
    }

    /// 5. The footer of a new Word document says where it is kept: this iPad.
    func testK5FooterSaysThisIpad() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        at(25, 97).tap()                 // New, at the top of the rail
        step(2)
        tapText("Word", fallback: (623, 555))
        step(3)
        shot("5-0-word-footer")
        let seen = read("K5 footer")
        XCTAssertNotNil(find("this iPad", in: seen), "the footer says the document is kept on this iPad")
        XCTAssertNil(find("this Mac", in: seen), "no \"this Mac\" on screen")
    }

    /// 6. Hardware shortcuts work on a document opened without the keyboard,
    /// and a mode switch keeps the keyboard down.
    func testK6ShortcutsOnUnfocusedDocument() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        XCTAssertEqual(overlap(), 0, "the document opened without the keyboard")
        command("2")
        step(2)
        shot("6-0-command-2-source")
        XCTAssertTrue(handled("2"), "⌘2 reached Markie")
        XCTAssertNotNil(find("**bold words**", in: read("K6 source")), "⌘2 shows the Markdown source")
        XCTAssertEqual(overlap(), 0, "the mode switch keeps the keyboard down")
        command("1")
        step(2)
        XCTAssertNil(find("**bold words**", in: read("K6 rich")), "⌘1 goes back to the rich view")
        XCTAssertEqual(overlap(), 0, "still down")
        command("s")
        step()
        XCTAssertTrue(handled("s"), "⌘S reached Markie")
        log("K6 keys: \(traceLines().filter { $0.hasPrefix("key down") })")
    }

    /// 10. ⌘F on a document opened without the keyboard opens Find. On the
    /// iPad simulator XCUITest's ⌘F often never reaches the app at all (no
    /// press arrives, in any state, with or without the keyboard), so this
    /// cycles through the ways XCUITest sends it until a press arrives, and
    /// skips only if none does. A press that arrives must open Find.
    func testK10CommandFOnUnfocusedDocument() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        XCTAssertEqual(overlap(), 0, "the document opened without the keyboard")
        let sends: [() -> Void] = [
            { self.command("f") },
            { self.app.typeKey("f", modifierFlags: .command) },
            { self.app.typeKey(XCUIKeyboardKey(rawValue: "f"), modifierFlags: .command) },
        ]
        var arrived = false
        for n in 0..<9 {
            sends[n % sends.count]()
            step(2)
            arrived = traceLines().contains { $0.hasPrefix("press began 9 ") }
            log("K10 try \(n): arrived \(arrived)")
            if arrived { break }
        }
        guard arrived else { throw XCTSkip("XCUITest did not deliver ⌘F to the app in any form") }
        step()
        shot("10-0-command-f-find")
        XCTAssertTrue(handled("f"), "⌘F reached Markie and was handled")
        let seen = read("K10 find")
        XCTAssertTrue(seen.contains { $0.text.localizedCaseInsensitiveContains("find") || $0.text.contains("0/0") || $0.text.localizedCaseInsensitiveContains("results") },
                      "the find bar shows")
    }

    /// 7. With a hardware keyboard, an opened document takes the typing at once.
    func testK7HardwareKeyboardFocusesOnOpen() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc], hardwareKeyboard: true)
        skipWelcome()
        app.typeText("Typed at once ")
        step(2)
        shot("7-0-hardware-keyboard-typing")
        XCTAssertNotNil(find("Typed at once", in: read("K7 typed")), "typing lands in the document without a tap")
    }

    /// 9. A hardware keyboard connected after the document opened: the first
    /// character typed goes into the text, and so do the rest.
    func testK9TypingIntoHeldDocument() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        XCTAssertEqual(overlap(), 0, "the document opened without the keyboard")
        for key in ["z", "q", "x"] { app.typeKey(key, modifierFlags: []); step(0.3) }
        step(2)
        shot("9-0-typed-into-held-document")
        log("K9 trace: \(traceLines().filter { $0.hasPrefix("typed") || $0.hasPrefix("key down") })")
        XCTAssertTrue(traceLines().contains { $0.hasPrefix("typed \"z\" while the keyboard was held") }, "the first key ended the hold")
        XCTAssertNotNil(find("zqxKeyboard", in: read("K9 typed")), "every typed character is in the text, in order")
    }

    /// Everything in the focused editor, as ⌘A and ⌘C copy it.
    func copyAll() -> String {
        UIPasteboard.general.string = ""
        var all = ""
        for _ in 0..<3 where all.isEmpty {
            command("a")
            step(1)
            command("c")
            step(1.5)
            all = UIPasteboard.general.string ?? ""
        }
        return all
    }

    /// 12. ⌥⌘G in Source, on a document opened without the keyboard (lane
    /// L's question for H5): the Go to Line field takes the keyboard's focus,
    /// "9" and Return go to line 9 and type nothing into the document, and
    /// typing goes on in the text there.
    func testK12GoToLineOnHeldDocument() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        let original = (try? String(contentsOfFile: doc, encoding: .utf8)) ?? ""
        launch([doc])
        skipWelcome()
        XCTAssertEqual(overlap(), 0, "the document opened without the keyboard")
        command("2")
        step(2)
        XCTAssertNotNil(find("**bold words**", in: read("K12 source")), "⌘2 shows the Markdown source")
        XCTAssertEqual(overlap(), 0, "the mode switch keeps the keyboard down")
        // Line 9 is "Line 003 of the keyboard test.": the heading, a blank,
        // the paragraph, a blank, then a line and a blank each.
        var opened = false
        for n in 0..<4 where !opened {
            XCUIElement.perform(withKeyModifiers: [.command, .option]) { app.typeKey("g", modifierFlags: []) }
            step(2)
            opened = find("Go to line", in: read("K12 go to line \(n)")) != nil
                || traceLines().contains { $0.hasPrefix("key down") && $0.contains("key: \"g\"") && $0.hasSuffix("handled true") }
        }
        guard opened else { throw XCTSkip("XCUITest did not deliver ⌥⌘G to the app") }
        shot("12-0-go-to-line-open")
        let fieldKeys = traceLines().filter { $0.contains("keyboard") || $0.contains("input field") }
        log("K12 after ⌥⌘G: overlap \(overlap()), keyboards \(app.keyboards.count), trace \(fieldKeys.suffix(6))")
        app.typeText("9")
        step()
        app.typeText("\n")
        step(2)
        app.typeText("Z")
        step(2)
        shot("12-1-went-to-line-9")
        let all = copyAll()
        log("K12 source: \(all.prefix(200).debugDescription)")
        let expected = original.replacingOccurrences(of: "\n\nLine 003 of", with: "\n\nZLine 003 of")
        XCTAssertNotEqual(original, expected, "the fixture has line 9")
        XCTAssertEqual(all.trimmingCharacters(in: .newlines), expected.trimmingCharacters(in: .newlines),
                       "\"9\" and Return went into the field and typed nothing; Z went in at line 9")
        command("1")
        step()
    }

    /// 13. A tap into a document opened without the keyboard, and typing at
    /// once, before UIKit hands the lifted finger to the app (lane N's
    /// `release_lifted_tap` hands it over for the key): the key that lets the
    /// keyboard up goes into the text at the tap, whole, with the rest.
    func testK13TapAndTypeAtOnce() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        guard let line = find("Line 002", in: read("K13 open")) else { return XCTFail("the second line is not on screen") }
        XCTAssertEqual(overlap(), 0, "the document opened without the keyboard")
        at(line.frame.minX + 2, line.frame.midY).tap()
        app.typeText("Qx")
        step(2)
        shot("13-0-tap-and-type")
        log("K13 trace: \(traceLines().filter { $0.hasPrefix("typed") || $0.contains("released for a key") || $0.hasPrefix("key down") }.suffix(8))")
        let all = copyAll()
        log("K13 text: \(all.prefix(160).debugDescription)")
        let lines = all.split(separator: "\n").filter { $0.contains("Q") }
        log("K13 lines with the keys: \(lines)")
        XCTAssertEqual(all.components(separatedBy: "Qx").count - 1, 1, "both keys went in together, in order, once")
        XCTAssertTrue(lines.contains { $0.contains("Qx") && $0.contains("ine 002") }, "they went in at the tap, on line 002: \(lines)")
    }

    /// A second Markdown document in Markie's folder, for a test to open by
    /// a tap rather than a launch argument.
    @discardableResult
    func extraFixture(_ name: String, _ text: String) -> String? {
        guard let folder = simData?.appendingPathComponent("Documents/Markie") else { return nil }
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let url = folder.appendingPathComponent(name)
        try? text.write(to: url, atomically: true, encoding: .utf8)
        return url.path
    }

    /// 14. A document opened by a tap, on a Search result, opens with the
    /// keyboard down, though the Search field had it up. The tap's own
    /// handling holds the keyboard for the new editor; the tap must not end
    /// that hold as a tap outside the text would.
    func testK14SearchResultTapOpensWithoutKeyboard() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        extraFixture("searchable-k.md", "# Searchable target K\n\nA document lane K opens from a Search result.\n")
        launch([doc])
        skipWelcome()
        XCTAssertEqual(overlap(), 0, "the first document opened without the keyboard")
        at(25, 137).tap()   // Search, under New in the rail
        step(2)
        app.typeText("Searchable target")
        step(3)
        shot("14-0-search-results")
        XCTAssertGreaterThan(overlap(), 100, "the Search field had the keyboard up")
        let seen = read("K14 results")
        // The result row, under RESULTS: its file name, or its first lines.
        guard let results = find("RESULTS", in: seen),
              let hit = seen.first(where: { $0.frame.minY > results.frame.maxY && ($0.text.localizedCaseInsensitiveContains("searchable-k") || $0.text.contains("lane K opens")) })
        else { return XCTFail("no Search result for the second document") }
        at(hit.frame.midX, hit.frame.midY).tap()
        step(3)
        shot("14-1-opened-from-search")
        log("K14 opened: overlap \(overlap()), keyboards \(app.keyboards.count), trace \(traceLines().filter { $0.contains("keyboard hold") || $0.hasPrefix("keyboard overlap") || $0.hasPrefix("tap check") }.suffix(6))")
        let opened = read("K14 opened")
        XCTAssertNil(find("RESULTS", in: opened), "the Search panel closed")
        XCTAssertNotNil(opened.first { $0.text.contains("Searchable target K") && !$0.text.contains("#") }, "the Search result's document is open")
        XCTAssertEqual(overlap(), 0, "the document opened from a tap keeps the keyboard down")
        XCTAssertEqual(app.keyboards.count, 0, "no keyboard shows")
        // A tap in its text still raises the keyboard.
        if let line = find("A document lane K opens", in: opened) {
            at(line.frame.midX, line.frame.midY).tap()
            step(2)
            XCTAssertGreaterThan(overlap(), 100, "a tap in the opened document's text raises the keyboard")
        }
    }

    /// 15. New, then Markdown, after a document opened without the keyboard:
    /// the blank page takes the keyboard, and typing lands in it. The blank
    /// page reuses the held document's editor.
    func testK15NewMarkdownAfterHeldDocument() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        XCTAssertEqual(overlap(), 0, "the document opened without the keyboard")
        at(25, 97).tap()    // New, at the top of the rail
        step(2)
        shot("15-0-new-menu")
        let seen = read("K15 new")
        guard let markdown = seen.first(where: { $0.text.trimmingCharacters(in: .whitespaces).caseInsensitiveCompare("Markdown") == .orderedSame }) else {
            return XCTFail("no Markdown choice on the New sheet")
        }
        at(markdown.frame.midX, markdown.frame.midY).tap()
        step(3)
        shot("15-1-blank-page")
        log("K15 blank page: overlap \(overlap()), keyboards \(app.keyboards.count)")
        XCTAssertGreaterThan(overlap(), 100, "the blank page takes the keyboard")
        app.typeText("Blank page words")
        step(2)
        XCTAssertNotNil(find("Blank page words", in: read("K15 typed")), "typing lands in the blank page")
    }

    /// 16. A tap in the empty page under a short document's last line raises
    /// the keyboard, as in Notes: the editor puts the caret at the end.
    func testK16TapUnderShortDocumentRaisesKeyboard() throws {
        guard let doc = extraFixture("short-k.md", "# Short K\n\nOne line of lane K text.\n") else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        guard let line = find("One line of lane K", in: read("K16 open")) else { return XCTFail("the short document is not on screen") }
        XCTAssertEqual(overlap(), 0, "the document opened without the keyboard")
        at(line.frame.midX, line.frame.maxY + 400).tap()
        step(2)
        shot("16-0-tap-under-last-line")
        log("K16 tap under the last line: overlap \(overlap()), keyboards \(app.keyboards.count), trace \(traceLines().filter { $0.hasPrefix("tap check") || $0.contains("keyboard hold") }.suffix(4))")
        XCTAssertGreaterThan(overlap(), 100, "a tap under the last line raises the keyboard")
    }

    /// 17. The keyboard coming up over a Word document leaves the page where
    /// it was: the text keeps its place and size, and only less of it shows.
    /// Uses lane C's selection.docx (scripts/ios-uitest-selection.sh seeds it).
    func testK17KeyboardKeepsWordPageInPlace() throws {
        guard let folder = simData?.appendingPathComponent("Documents/Markie") else { return XCTFail("SIM_DATA is not set") }
        let docx = folder.appendingPathComponent("selection.docx")
        guard FileManager.default.fileExists(atPath: docx.path) else { throw XCTSkip("selection.docx is not seeded (run scripts/ios-uitest-selection.sh)") }
        launch([docx.path])
        skipWelcome()
        step(2)
        XCTAssertEqual(overlap(), 0, "the Word document opened without the keyboard")
        guard let before = find("alpha bravo", in: read("K17 before")) else { return XCTFail("the Word text is not on screen") }
        shot("17-0-word-keyboard-down")
        at(before.frame.maxX - 20, before.frame.midY).tap()
        step(3)
        XCTAssertGreaterThan(overlap(), 100, "a tap in the Word text raises the keyboard")
        shot("17-1-word-keyboard-up")
        guard let after = find("alpha bravo", in: read("K17 after")) else { return XCTFail("the Word text left the screen when the keyboard came up") }
        log("K17 alpha bravo: before \(before.frame), after \(after.frame)")
        XCTAssertEqual(after.frame.minX, before.frame.minX, accuracy: 6, "the line kept its place across")
        XCTAssertEqual(after.frame.midY, before.frame.midY, accuracy: 6, "the line kept its place down")
        XCTAssertEqual(after.frame.height, before.frame.height, accuracy: 3, "the text kept its size")
    }

    /// 8. A long press on a document opened without the keyboard selects a
    /// word and shows the edit menu (lanes C and G).
    func testK8LongPressOnUnfocusedDocument() throws {
        guard let doc = fixture() else { return XCTFail("SIM_DATA is not set") }
        launch([doc])
        skipWelcome()
        guard let line = find("Line 002", in: read()) else { return XCTFail("the second line is not on screen") }
        at(line.frame.minX + 15, line.frame.midY).press(forDuration: 1.0)
        step()
        shot("8-0-long-press")
        XCTAssertTrue(app.menuItems["Copy"].waitForExistence(timeout: 3), "the edit menu shows Copy")
    }
}

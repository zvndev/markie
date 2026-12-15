import XCTest

/// iPad lane J (ENG-9449): a file from outside the app, saved while the app is
/// killed halfway through the save.
///
/// rust/scripts/ios-uitest-safe-save.sh puts OUTSIDE_DOC in the Files app's
/// "On My iPad" storage, which is outside Markie's container, and runs these.
/// A debug build pauses halfway through writing the bytes when
/// MARKIE_RS_IOS_SAVE_PAUSE_MS is set, and says so in ipad-probe.log
/// (crates/markie-core/src/storage/outside.rs). The test waits for that line,
/// then kills the app. Points are for a 13-inch iPad Pro in portrait.
final class SafeSaveJTests: XCTestCase {
    let env = ProcessInfo.processInfo.environment
    lazy var app = XCUIApplication(bundleIdentifier: "com.zvn.markie.rs.ipadspike")

    var doc: String { env["OUTSIDE_DOC"]! }
    var original: String { env["OUTSIDE_ORIGINAL"]! }
    var probeLog: String { (env["SIM_DATA"]! as NSString).appendingPathComponent("Library/Application Support/Markie RS/ipad-probe.log") }

    func shot(_ name: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let data = XCUIScreen.main.screenshot().pngRepresentation
        try? data.write(to: URL(fileURLWithPath: out).appendingPathComponent("\(name).png"))
    }

    func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    func log(_ line: String) {
        let url = URL(fileURLWithPath: env["SPIKE_OUT"] ?? NSTemporaryDirectory()).appendingPathComponent("lane-j.log")
        let text = line + "\n"
        if let handle = try? FileHandle(forWritingTo: url) {
            handle.seekToEndOfFile(); handle.write(text.data(using: .utf8)!); try? handle.close()
        } else {
            try? text.write(to: url, atomically: true, encoding: .utf8)
        }
    }

    func step(_ seconds: Double = 1.5) { Thread.sleep(forTimeInterval: seconds) }

    func bytes(_ path: String) -> Data { FileManager.default.contents(atPath: path) ?? Data() }

    override func setUpWithError() throws {
        // Run by scripts/ios-uitest-safe-save.sh, which makes the outside
        // file; skipped in the one-run suite (ios-uitest-all.sh).
        guard let doc = env["OUTSIDE_DOC"], !doc.isEmpty else {
            throw XCTSkip("no outside file (run scripts/ios-uitest-safe-save.sh)")
        }
        continueAfterFailure = false
        // Every test starts from the original file and an empty probe log.
        try? FileManager.default.removeItem(atPath: doc)
        try! FileManager.default.copyItem(atPath: original, toPath: doc)
        try? FileManager.default.removeItem(atPath: probeLog)
    }

    func launch(_ extra: [String: String] = [:], withDoc: Bool = true) {
        app.terminate()
        app.launchArguments = withDoc ? [doc] : []
        app.launchEnvironment = extra
        app.launch()
        step(5)
    }

    /// Taps a point in the document until the on-screen keyboard shows that
    /// it has focus: a slow launch can still be drawing at the first tap.
    /// Types once an element holds keyboard focus again: a key that moves
    /// focus (Command-K to the palette) leaves a moment without one.
    func typeWhenFocused(_ text: String) {
        let focused = app.descendants(matching: .any).matching(NSPredicate(format: "hasKeyboardFocus == true")).firstMatch
        _ = focused.waitForExistence(timeout: 5)
        app.typeText(text)
    }

    func focus(_ x: CGFloat, _ y: CGFloat) {
        // What typeKey needs: an element XCUITest sees as holding focus.
        let focused = app.descendants(matching: .any).matching(NSPredicate(format: "hasKeyboardFocus == true")).firstMatch
        for _ in 0..<5 {
            at(x, y).tap()
            if focused.waitForExistence(timeout: 3) { return }
        }
    }

    /// Types at the end of the first paragraph and presses Command-S.
    func editAndSave(_ text: String) {
        type(text)
        app.typeKey("s", modifierFlags: .command)
    }

    func type(_ text: String) {
        focus(600, 234)
        step(1)
        app.typeKey(.rightArrow, modifierFlags: .command)
        typeWhenFocused(text)
        step(0.5)
    }

    /// A launch whose save pauses halfway. The save comes from a launch
    /// probe 12 s in, after the typing: a Command-S from XCUITest would wait
    /// for the app to go idle, which a paused save never lets it do.
    func launchToPause(_ extra: [String: String]) {
        var env = extra
        env["MARKIE_RS_IOS_SAVE_PAUSE_MS"] = "30000"
        env["MARKIE_RS_IOS_PROBE"] = "sleep:10000,action:markie::Save"
        launch(env)
    }

    /// Waits for the save to reach its pause, then kills the app.
    func killMidSave(_ name: String) {
        let deadline = Date().addingTimeInterval(20)
        var pid: pid_t = 0
        while Date() < deadline {
            if let log = try? String(contentsOfFile: probeLog, encoding: .utf8),
               let line = log.split(separator: "\n").first(where: { $0.contains("save paused in pid ") }) {
                pid = pid_t(line.split(separator: " ")[4]) ?? 0
                break
            }
            step(0.2)
        }
        XCTAssertGreaterThan(pid, 0, "the save never reached its pause")
        log("\(name): paused; the file has \(bytes(doc).count) bytes")
        shot(name)
        // SIGKILL, as iOS ends an app it must: no clean-up runs. (terminate()
        // waits for the app to exit, which lets the save finish first.) A
        // simulator app is a process on the Mac, so the runner can signal it.
        XCTAssertEqual(kill(pid, SIGKILL), 0, "the app could not be killed")
        step(2)
        log("\(name): killed \(pid); the file has \(bytes(doc).count) bytes; probe log:\n\((try? String(contentsOfFile: probeLog, encoding: .utf8)) ?? "")")
    }

    /// The first-run step, closed once ("Skip for now"); it stays closed.
    func testJ0Welcome() {
        launch()
        shot("J-0-1-welcome")
        at(614, 789).tap()
        step(1)
    }

    /// The old way, rewriting the file in place, to show what the test
    /// catches: the file is left cut short.
    func testJ1InPlaceSaveIsCutShort() {
        let before = bytes(doc)
        launchToPause(["MARKIE_RS_IOS_SAVE_LEGACY": "1"])
        type(" Saved in place.")
        killMidSave("J-1-1-in-place-save-paused")
        let after = bytes(doc)
        XCTAssertLessThan(after.count, before.count, "an in-place save cut short leaves a short file")
        try? "\(before.count) bytes before, \(after.count) after the kill".write(toFile: (env["SPIKE_OUT"]! as NSString).appendingPathComponent("j1-sizes.txt"), atomically: true, encoding: .utf8)
    }

    /// The new way: killed halfway, the file is still the original, byte for
    /// byte. Then a save that finishes, a relaunch that reopens the file from
    /// its bookmark, and a second save through it.
    func testJ2SafeSaveSurvivesAKill() {
        let before = bytes(doc)
        launchToPause([:])
        type(" Saved whole.")
        killMidSave("J-2-1-safe-save-paused")
        XCTAssertEqual(bytes(doc), before, "a save killed halfway leaves the original whole")

        // The relaunch offers the edit back from Markie's crash journal.
        launch()
        shot("J-2-2-reopened-after-kill")
        at(923, 91).tap()      // Restore, in the recovery bar
        step(2)
        shot("J-2-3-restored")
        focus(600, 300)
        step(1)
        app.typeKey("s", modifierFlags: .command)
        step(3)
        let saved = String(data: bytes(doc), encoding: .utf8) ?? ""
        XCTAssertTrue(saved.contains("Saved whole."), "the finished save reached the file")
        XCTAssertGreaterThan(saved.count, before.count)
        XCTAssertTrue(saved.hasSuffix("The last line of the outside file.\n"), "the whole file, to its last line")

        // Relaunch, then reopen the file from Recent, which reaches it through
        // the bookmark made again after the swap, and save a second time.
        launch()
        at(25, 191).tap()      // the clock icon: recent documents
        step(2)
        shot("J-2-4-recent-after-save")
        at(110, 330).tap()     // the first card: the outside file
        step(3)
        editAndSave(" And again.")
        step(3)
        shot("J-2-5-second-save")
        let again = String(data: bytes(doc), encoding: .utf8) ?? ""
        XCTAssertTrue(again.contains("And again."), "a second save after the swap reached the file")
        XCTAssertTrue(again.hasSuffix("The last line of the outside file.\n"))
    }
}

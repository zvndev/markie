import XCTest

/// iPad lane J (ENG-9449): the office, platform, agents and web view rows of
/// AUDIT-OFFICE-PLATFORM.md and AUDIT-AGENTS-WEB.md, one screenshot per check.
/// rust/scripts/ios-uitest-audit.sh seeds made-up fixtures in Markie's own
/// Documents/Markie folder first. Commands reach the app through the launch
/// probe (MARKIE_RS_IOS_PROBE, crates/markie-app/src/ios/probe.rs) and taps at
/// points on a 13-inch iPad Pro in portrait (1032 x 1376).
final class AuditJTests: XCTestCase {
    let env = ProcessInfo.processInfo.environment
    lazy var app = XCUIApplication(bundleIdentifier: "com.zvn.markie.rs.ipadspike")

    func shot(_ name: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let data = XCUIScreen.main.screenshot().pngRepresentation
        try? data.write(to: URL(fileURLWithPath: out).appendingPathComponent("\(name).png"))
    }

    func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    func step(_ seconds: Double = 1.5) { Thread.sleep(forTimeInterval: seconds) }

    func fixture(_ name: String) -> String {
        (env["SIM_DATA"]! as NSString).appendingPathComponent("Documents/Markie/\(name)")
    }

    func launch(_ file: String?, probe: [String] = [], extra: [String: String] = [:]) {
        app.terminate()
        app.launchArguments = file.map { [fixture($0)] } ?? []
        var environment = extra
        if !probe.isEmpty { environment["MARKIE_RS_IOS_PROBE"] = probe.joined(separator: ",") }
        app.launchEnvironment = environment
        app.launch()
        step(5)
    }

    override func setUpWithError() throws {
        // Run by scripts/ios-uitest-audit.sh and the one-run suite
        // (ios-uitest-all.sh), which seed the fixtures and set J_AUDIT.
        guard env["J_AUDIT"] == "1" else {
            throw XCTSkip("audit fixtures not seeded (run scripts/ios-uitest-audit.sh)")
        }
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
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

    /// Types into the document and saves with Command-S.
    func typeAndSave(_ x: CGFloat, _ y: CGFloat, _ text: String) {
        focus(x, y)
        step(1)
        typeWhenFocused(text)
        step(0.5)
        app.typeKey("s", modifierFlags: .command)
        step(2)
    }

    // 17.298, 17.299, 17.312: a Word file in its page view, edited and saved.
    func testK01WordEditSave() {
        launch("report.docx")
        shot("k01-1-word-page")
        typeAndSave(400, 330, "Edited on iPad. ")
        shot("k01-2-word-saved")
    }

    // 17.304, 23.6: a Word file's own PDF export, then its print path.
    func testK02WordPdf() {
        launch("report.docx", probe: ["action:markie::ExportPdfLight"])
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout: 5), "the review-comments question is a UIKit alert")
        shot("k02-1-word-export-pdf")
        alert.buttons["OK"].tap()   // the document text only
        step(5)
        shot("k02-2-word-export-picker")
    }

    func testK03WordPrint() {
        launch("report.docx", probe: ["action:markie::Print"])
        step(8)
        shot("k03-1-word-print")
    }

    // 17.301: RTF and ODT, edited and saved in their own format.
    func testK04Rtf() {
        launch("simple.rtf")
        shot("k04-1-rtf")
        typeAndSave(400, 330, "Edited on iPad. ")
        shot("k04-2-rtf-saved")
    }

    func testK05Odt() {
        // A LibreOffice ODT with features Markie can't keep opens read-only,
        // as on the Mac: there is nothing to type into.
        launch("report.odt")
        shot("k05-1-odt")
    }

    // 17.302: an HTML file asks before converting.
    func testK06Html() {
        launch("page.html")
        shot("k06-1-html")
    }

    // 18.x: Darkmown, its trust step, rotation and a second window.
    func testK07Darkmown() {
        launch("Everything.wd")
        shot("k07-1-wd-untrusted")
        at(955, 134).tap()     // Trust this document
        step(3)
        shot("k07-2-wd-trusted")
        XCUIDevice.shared.orientation = .landscapeLeft
        step(3)
        shot("k07-3-wd-landscape")
        XCUIDevice.shared.orientation = .portrait
        step(3)
        shot("k07-4-wd-portrait-again")
        // A second window, then the .wd again from its Recent list.
        app.typeKey("n", modifierFlags: [.command, .alternate])
        step(5)
        shot("k07-5-second-window")
        // A new window lands on Recent (welcome.rs, open_launch_page); a tap
        // on the rail's clock here would close it again.
        at(110, 330).tap()     // the first card: Everything.wd
        step(4)
        shot("k07-6-wd-in-second-window")
        // Back to one window, as A5 does, so later tests start with one scene.
        app.terminate()
        app.launchEnvironment["MARKIE_UITEST_ACTIONS"] = "one-window@3"
        app.launch()
        step(6)
        app.terminate()
    }

    func testK08Mp4() {
        launch("clip.md")
        shot("k08-1-mp4-card")
        at(475, 447).tap()     // Play video
        step(3)
        shot("k08-2-mp4-playing")
        step(2)
        shot("k08-3-mp4-later")
    }

    // 15.1, 15.15: agents on iPad are Cloud agents.
    func testK09Agents() {
        launch(nil, probe: ["action:markie::OpenSettings"])
        step(2)
        shot("k09-1-settings")
    }

    // 23.1 to 23.4: export from a Markdown file.
    func testK10ExportHtml() {
        launch("iPad-spike.md", probe: ["action:markie::ExportHtml"])
        step(3)
        shot("k10-1-export-html")
    }

    func testK11ExportPdf() {
        launch("iPad-spike.md", probe: ["action:markie::ExportPdfDark"])
        step(6)
        shot("k11-1-export-pdf-dark")
    }

    func testK12SaveAs() {
        launch("iPad-spike.md", probe: ["action:markie::SaveAs"])
        step(3)
        shot("k12-1-save-as")
    }

    // 27.429: Help > Share Crash Log.
    func testK13CrashLog() {
        launch(nil, probe: ["app-action:markie_logs::RevealCrashLog"])
        // A UIKit alert (gpui_ios `prompt`): XCUITest can see it, unlike
        // GPUI's own drawing, and a tap answers it.
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout: 20), "the prompt is a UIKit alert")
        XCTAssertTrue(alert.staticTexts["No crashes have been recorded yet."].exists)
        shot("k13-1-crash-log")
        alert.buttons["OK"].tap()
        step(1.5)
        XCTAssertFalse(app.alerts.firstMatch.exists, "a tap on OK answers the prompt")
        shot("k13-2-answered")
    }

    // 22.x: the vault page.
    func testK14Vault() {
        launch(nil, probe: ["action:markie_vault_page::ToggleVault"])
        step(2)
        shot("k14-1-vault")
    }

    // 31.476: the "Bring your documents" step in iPad words, reached through
    // Settings > Files (first run shows it only beside the welcome document).
    func testK15Welcome() {
        launch(nil, probe: ["action:markie::OpenSettings"])
        step(2)
        at(392, 515).tap()     // Files tab
        step(1)
        shot("k15-1-files-tab")
        at(773, 711).tap()     // Choose folders...
        step(3)
        shot("k15-2-bring-docs")
    }

    // 15.1 and 15.15: the Agents dialog opens on Cloud (remote) agents.
    func testK16Agents() {
        launch("iPad-spike.md")
        focus(600, 300)        // the keyboard is up, so ⌘K reaches Markie
        shot("k16-0-rail-under-keyboard")
        app.typeKey("k", modifierFlags: .command)
        step(1)
        typeWhenFocused("connect an agent")
        step(1)
        shot("k16-1-palette")
        typeWhenFocused("\n")
        step(2)
        shot("k16-2-agents")
    }

    // 16.1: the Skills and agent files view, from the command palette.
    func testK17Skills() {
        launch("iPad-spike.md")
        focus(600, 300)
        app.typeKey("k", modifierFlags: .command)
        step(1)
        typeWhenFocused("skills")
        step(1)
        typeWhenFocused("\n")
        step(2)
        shot("k17-1-skills")
        app.typeKey("k", modifierFlags: .command)
        step(1)
        typeWhenFocused("skills")
        step(1)
        typeWhenFocused("\n")
        step(2)
        shot("k17-2-skills-view")
    }

    // 23.4: a converted copy (DOCX) from the command palette.
    func testK18ConvertedCopy() {
        launch("iPad-spike.md")
        focus(600, 300)
        app.typeKey("k", modifierFlags: .command)
        step(1)
        typeWhenFocused("export as docx")
        step(1)
        typeWhenFocused("\n")
        step(6)
        shot("k18-1-export-docx")
    }

    // 18.5 and 18.10: a picture beside the .wd shows in the trusted preview,
    // and a web link in it opens in Safari, not in the preview. Both are
    // super-nightly features on the Mac too (MARKIE_RS_NIGHTLY=1).
    func testK19DarkmownPictureAndLink() {
        launch("Everything.wd", extra: ["MARKIE_RS_NIGHTLY": "1"])
        at(955, 134).tap()     // Trust this document
        step(3)
        shot("k19-1-wd-picture")
        // The preview is a WKWebView, so XCUITest can see its content.
        XCTAssertTrue(app.images["A picture"].waitForExistence(timeout: 5), "the picture beside the file shows")
        let link = app.links["web link"]
        XCTAssertTrue(link.waitForExistence(timeout: 5))
        link.tap()
        step(4)
        let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
        shot("k19-2-after-link")
        XCTAssertEqual(safari.state, .runningForeground, "the web link opens in Safari")
    }

    /// ENG-9513: Darkmown trust belongs to the text, not the window. Trusted
    /// in the first window, the same .wd opens trusted in a second one, and
    /// Revoke trust there takes it back. GPUI draws no accessibility tree,
    /// so the test reads the preview's own trace (MARKIE_RS_DEBUG_WD, which
    /// on iPad also goes to the container's tmp/markie-wd-trace.log): each
    /// frame the preview builds says whether it is trusted.
    func testK20DarkmownTrustInEveryWindow() {
        let trace = (env["SIM_DATA"]! as NSString).appendingPathComponent("tmp/markie-wd-trace.log")
        try? FileManager.default.removeItem(atPath: trace)
        func lines() -> [Substring] {
            ((try? String(contentsOfFile: trace, encoding: .utf8)) ?? "").split(separator: "\n")
        }
        /// Previews built so far: one per window that shows the .wd.
        func previews() -> Int { lines().filter { $0.contains("preview frame created") }.count }
        /// The trust of the newest frame a preview built, in any window.
        func lastFrameTrusted() -> Bool? {
            guard let last = lines().last(where: { $0.contains("frame shows") }) else { return nil }
            return last.contains("trusted=true")
        }
        launch("Everything.wd", extra: ["MARKIE_RS_DEBUG_WD": "1"])
        XCTAssertEqual(previews(), 1)
        XCTAssertEqual(lastFrameTrusted(), false, "the .wd opens untrusted")
        at(955, 134).tap()     // Trust this document
        step(3)
        XCTAssertEqual(lastFrameTrusted(), true, "Trust rebuilds the frame trusted")
        // A second window, then the .wd again from the Recent page it opens on.
        app.typeKey("n", modifierFlags: [.command, .alternate])
        step(5)
        shot("k20-1-second-window-on-recent")
        // A new window lands on Recent (welcome.rs, open_launch_page).
        at(110, 330).tap()     // the first card: Everything.wd
        step(5)
        shot("k20-2-wd-trusted-in-second-window")
        // Only the second window's own preview proves anything: the first
        // window's frame was trusted already.
        XCTAssertEqual(previews(), 2, "the second window built its own preview")
        XCTAssertEqual(lastFrameTrusted(), true, "the second window shows the same text trusted")
        at(976, 134).tap()     // Revoke trust, in the second window
        step(3)
        shot("k20-3-wd-revoked-in-second-window")
        XCTAssertEqual(lastFrameTrusted(), false, "Revoke trust in the second window takes it back")
        // iPadOS brings the second scene back at every later launch; close it,
        // as IpadAKeysMenusWindowsTests.testA5NewWindow does.
        app.terminate()
        app.launchEnvironment["MARKIE_UITEST_ACTIONS"] = "one-window@3"
        app.launch()
        step(6)
        app.terminate()
    }
}

import XCTest

/// iPad lane B (ENG-9429): the Files picker, drag and drop, and the rich
/// clipboard. Drives the installed Markie RS with real touches and saves a
/// screenshot after each step to SPIKE_OUT.
///
/// `scripts/ios-uitest-files.sh` seeds the files these tests pick: a Markdown
/// file in "On My iPad" (the Files app's local storage, outside Markie's
/// container) and one for the drag source.
/// Coordinates are points on a 13-inch iPad Pro in portrait (1032 x 1376).
final class LaneBFilesTests: XCTestCase {
    let env = ProcessInfo.processInfo.environment
    lazy var app = XCUIApplication(bundleIdentifier: "com.zvn.markie.rs.ipadspike")

    func shot(_ name: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let data = XCUIScreen.main.screenshot().pngRepresentation
        try? data.write(to: URL(fileURLWithPath: out).appendingPathComponent("\(name).png"))
    }

    func log(_ line: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let url = URL(fileURLWithPath: out).appendingPathComponent("lane-b.log")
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

    /// Launches Markie with the given test actions (see markie-app's ios_uitest.rs).
    func launch(actions: String? = nil, extra: [String: String] = [:]) {
        app.terminate()
        app.launchEnvironment = extra
        if let actions { app.launchEnvironment["MARKIE_UITEST_ACTIONS"] = actions }
        app.launch()
        step(4)
    }

    /// Waits for any element whose label is `label`, in Markie or the picker.
    func element(_ label: String, timeout: Double = 15) -> XCUIElement? {
        let match = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", label)).firstMatch
        return match.waitForExistence(timeout: timeout) ? match : nil
    }

    /// Open shows the Files picker; a file chosen from "On My iPad" opens.
    func testB1OpenFromOnMyIPad() {
        launch(actions: "open@1")
        step(3)
        shot("b1-1-files-picker")
        guard let onMyIPad = element("On My iPad") else {
            XCTFail("The Files picker did not show On My iPad"); return
        }
        onMyIPad.tap()
        step(2)
        shot("b1-2-on-my-ipad")
        guard let file = element("lane-b-open") ?? element("lane-b-open.md") else {
            XCTFail("The seeded file is not in On My iPad"); return
        }
        log("b1: file element \(file.elementType.rawValue) frame \(file.frame) hittable \(file.isHittable)")
        // The thumbnail sits just above the name.
        let frame = file.frame
        app.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: frame.midX, dy: frame.minY - 50)).tap()
        step(4)
        shot("b1-3-opened")
        XCTAssertNil(element("On My iPad", timeout: 1), "The picker is still open")
    }

    /// Export saves a PDF into Files. The picker exports a placeholder by
    /// moving it to the chosen folder; Markie then writes the PDF there.
    /// ios-uitest-files.sh checks the file afterwards.
    func testB2ExportPdfToFiles() {
        if let doc = env["SPIKE_DOC"] { app.launchArguments = [doc] }
        launch(actions: "export-pdf@1")
        step(3)
        shot("b2-1-export-picker")
        guard let onMyIPad = element("On My iPad") else {
            XCTFail("The export picker did not show On My iPad"); return
        }
        onMyIPad.tap()
        step(2)
        shot("b2-2-on-my-ipad")
        guard let move = element("Move") ?? element("Save") ?? element("Export") else {
            XCTFail("The export picker has no Move button"); return
        }
        move.tap()
        step(5)
        shot("b2-3-exported")
        // Show the result in the Files picker.
        app.launchArguments = []
        launch(actions: "open@1")
        step(3)
        element("On My iPad")?.tap()
        step(2)
        shot("b2-4-pdf-in-files")
        log("b2: document.pdf listed: \(element("document", timeout: 3) != nil)")
        element("Cancel", timeout: 2)?.tap()
    }

    /// A dropped .md file opens. The app runs full screen, so the test cannot
    /// drag from the Files app beside it; gpui_ios's test drag source
    /// (GPUI_IOS_TEST_DRAG_SOURCE) offers a file through a plain
    /// NSItemProvider instead, and the drop goes through UIDropInteraction,
    /// item loading and GPUI's file-drop events like any other.
    func testB3DropMarkdownFileOpensIt() {
        guard let doc = env["SPIKE_DOC"] else { XCTFail("SPIKE_DOC is not set"); return }
        // SPIKE_DOC is <data>/Documents/Markie/iPad-spike.md.
        let data = URL(fileURLWithPath: doc).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let dropped = data.appendingPathComponent("tmp/lane-b-dropped.md").path
        app.launchArguments = [doc]
        launch(extra: ["GPUI_IOS_TEST_DRAG_SOURCE": dropped])
        shot("b3-1-before-drop")
        // The tag sits halfway down the right edge, 24 points in.
        let source = at(1032 - 24 - 60, 1376 / 2)
        source.press(forDuration: 1.2, thenDragTo: at(480, 300), withVelocity: .slow, thenHoldForDuration: 1.0)
        step(4)
        shot("b3-2-dropped-file-opened")
    }

    /// An image copied to the pasteboard pastes into a rich document. The
    /// runner copies a generated picture, as Photos or a screenshot would;
    /// Markie's Paste (dispatched by the test hook, as Command-V needs lane
    /// A's keys) reads it as an image and inserts it.
    func testB4PasteImageIntoRichDocument() {
        let size = CGSize(width: 480, height: 240)
        let image = UIGraphicsImageRenderer(size: size).image { context in
            UIColor.systemTeal.setFill()
            context.fill(CGRect(origin: .zero, size: size))
            let text = "Pasted from the pasteboard" as NSString
            text.draw(at: CGPoint(x: 32, y: 100), withAttributes: [
                .font: UIFont.boldSystemFont(ofSize: 30), .foregroundColor: UIColor.white,
            ])
        }
        // Explicit PNG bytes. `UIPasteboard.image` hands over a lazy image the
        // runner encodes on demand, and the runner is suspended once Markie is
        // in front, so the paste would find no data.
        UIPasteboard.general.setData(image.pngData()!, forPasteboardType: "public.png")
        log("b4: pasteboard has images: \(UIPasteboard.general.hasImages)")
        // scripts/ios-uitest-files.sh seeds a fresh lane-b-paste.md beside SPIKE_DOC.
        guard let doc = env["SPIKE_DOC"] else { XCTFail("SPIKE_DOC is not set"); return }
        let fresh = URL(fileURLWithPath: doc).deletingLastPathComponent()
            .appendingPathComponent("lane-b-paste.md").path
        app.launchArguments = [fresh]
        launch()
        // The caret at the end of the paragraph brings up the keyboard.
        at(640, 207).tap()
        step(3)
        // A fresh simulator shows the keyboard's tips sheet over the keyboard.
        for _ in 0..<4 where app.buttons["Continue"].waitForExistence(timeout: 2) {
            app.buttons["Continue"].tap()
            step(1)
        }
        shot("b4-1-caret")
        // The keyboard's Paste button sends `paste:`, a paste the user
        // started, so iOS hands over the image without asking.
        let paste = app.keyboards.buttons["Paste"].exists
            ? app.keyboards.buttons["Paste"] : app.buttons["Paste"]
        if paste.waitForExistence(timeout: 5) {
            log("b4: tapping the Paste button")
            paste.tap()
        } else {
            log("b4: no Paste button; tree:\n\(app.debugDescription)")
            XCTFail("the keyboard shows no Paste button")
        }
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        for label in ["Allow Paste", "Allow"] where springboard.buttons[label].waitForExistence(timeout: 2) {
            shot("b4-1b-allow-paste")
            springboard.buttons[label].tap()
            log("b4: answered \(label)")
            break
        }
        step(4)
        shot("b4-2-image-pasted")
    }
}

import XCTest

/// Drives the installed Markie RS (com.zvn.markie.rs.ipadspike) with real
/// touches and keys, and saves a screenshot after each step to SPIKE_OUT.
/// Coordinates are in points on a 13-inch iPad Pro in portrait (1032 x 1376).
final class MarkieSpikeTests: XCTestCase {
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

    func log(_ line: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let url = URL(fileURLWithPath: out).appendingPathComponent("uitest.log")
        let text = line + "\n"
        if let handle = try? FileHandle(forWritingTo: url) {
            handle.seekToEndOfFile(); handle.write(text.data(using: .utf8)!); try? handle.close()
        } else {
            try? text.write(to: url, atomically: true, encoding: .utf8)
        }
    }

    func step(_ seconds: Double = 1.5) { Thread.sleep(forTimeInterval: seconds) }

    override func setUp() {
        continueAfterFailure = true
        // Lane G: MARKIE_IOS_TRACE=1 on ios-uitest.sh turns on gpui_ios's trace.
        if env["MARKIE_IOS_TRACE"]?.isEmpty == false { app.launchEnvironment["MARKIE_IOS_TRACE"] = "1" }
        if let doc = env["SPIKE_DOC"] { app.launchArguments = [doc] }
        app.launch()
        step(4)
    }

    func test1Library() {
        shot("t1-0-launched")
        at(25, 198).tap()          // the folder icon in the rail
        step(); shot("t1-1-folders")
        at(25, 158).tap()          // the clock icon: recent documents
        step(); shot("t1-2-recent")
    }

    func test2Scroll() {
        at(520, 1000).press(forDuration: 0.05, thenDragTo: at(520, 400))
        step(); shot("t2-1-scrolled")
        // A fling: a fast drag released while moving, for momentum.
        at(520, 1100).press(forDuration: 0.02, thenDragTo: at(520, 700), withVelocity: .fast, thenHoldForDuration: 0)
        step(2); shot("t2-2-flung")
        at(520, 300).press(forDuration: 0.02, thenDragTo: at(520, 1300), withVelocity: .fast, thenHoldForDuration: 0)
        at(520, 300).press(forDuration: 0.02, thenDragTo: at(520, 1300), withVelocity: .fast, thenHoldForDuration: 0)
        step(2); shot("t2-3-back-to-top")
    }

    func test3Typing() {
        at(452, 234).tap()         // the end of the first paragraph
        step(2); shot("t3-1-caret")
        log("keyboards: \(app.keyboards.count), keys: \(app.keyboards.keys.count)")
        log("focused text views: \(app.descendants(matching: .any).matching(NSPredicate(format: "hasKeyboardFocus == true")).count)")
        // Hardware-style typing through XCTest's keyboard events.
        app.typeText(" Typed on iPad.")
        step(); shot("t3-2-typed")
        // Autocorrect: a common misspelling followed by a space.
        app.typeText(" teh ")
        step(); shot("t3-3-autocorrect")
        // Return and Backspace.
        app.typeText("\nNew line\u{8}\u{8}")
        step(); shot("t3-4-return-backspace")
        // A shortcut: Command-B should toggle bold if keys reach GPUI's keymap.
        app.typeKey("b", modifierFlags: .command)
        app.typeText("bold?")
        step(); shot("t3-5-cmd-b")
        // Arrow keys.
        app.typeKey(.leftArrow, modifierFlags: [])
        app.typeKey(.leftArrow, modifierFlags: [])
        app.typeText("|")
        step(); shot("t3-6-arrows")
    }

    func test4Selection() {
        at(330, 470).doubleTap()   // a word in the first list item
        step(); shot("t4-1-double-tap")
        at(660, 234).press(forDuration: 1.0)   // long press on a word
        step(); shot("t4-2-long-press")
        at(160, 234).press(forDuration: 0.3, thenDragTo: at(600, 234))
        step(); shot("t4-3-drag-select")
    }

    /// The control: a SwiftUI text field in the host app.
    func test0Control() {
        let host = XCUIApplication()
        host.launch()
        host.textFields["Control field"].tap()
        step(2)
        log("control: keyboards \(host.keyboards.count), focus \(host.textFields["Control field"].value(forKey: "hasKeyboardFocus") ?? "?")")
        host.typeText("teh ")
        step()
        log("control: field now '\(host.textFields["Control field"].value ?? "")'")
        shot("t0-control")
    }

    func test6LongPressOnWord() {
        at(330, 470).press(forDuration: 1.2)   // "editor" in the last list item
        step(); shot("t6-1-long-press-word")
        at(200, 560).tap()
        step()
        at(330, 470).press(forDuration: 1.0, thenDragTo: at(560, 470))
        step(); shot("t6-2-long-press-drag")
    }

    /// Taps on the on-screen keyboard, the way a finger types: this goes
    /// through UIKit's keyboard, so autocorrect and predictions apply.
    func test5SoftwareKeyboard() {
        at(452, 234).tap()         // the end of the first paragraph
        step(2)
        log("software keyboard visible: \(app.keyboards.firstMatch.exists)")
        shot("t5-0-keyboard-up")
        let keys = app.keyboards.keys
        func type(_ word: String) {
            for ch in word {
                let name = ch == " " ? "space" : String(ch)
                if keys[name].exists { keys[name].tap() } else { log("no key '\(name)'") }
            }
        }
        type(" I typed thsi ")      // "thsi" is a common misspelling
        step(); shot("t5-1-autocorrect")
        type("helo")
        step(); shot("t5-2-predictions")
        if keys["delete"].exists { keys["delete"].tap(); keys["delete"].tap() }
        step(); shot("t5-3-delete")
    }

    func test7Landscape() {
        XCUIDevice.shared.orientation = .landscapeLeft
        step(3); shot("t7-1-landscape")
        XCUIDevice.shared.orientation = .portrait
        step(2)
    }
}

import XCTest

/// iPad lane A (ENG-9428): hardware keys, the menu bar, the title bar under
/// the status bar, and a second window. Drives the installed Markie RS with
/// real touches and hardware key events, and saves a screenshot after each
/// step to SPIKE_OUT, named `a<test>-<step>`.
/// Coordinates are points on a 13-inch iPad Pro in portrait (1032 x 1376).
final class IpadAKeysMenusWindowsTests: XCTestCase {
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
        let url = URL(fileURLWithPath: out).appendingPathComponent("uitest-a.log")
        let text = line + "\n"
        if let handle = try? FileHandle(forWritingTo: url) {
            handle.seekToEndOfFile(); handle.write(text.data(using: .utf8)!); try? handle.close()
        } else {
            try? text.write(to: url, atomically: true, encoding: .utf8)
        }
    }

    func step(_ seconds: Double = 1.2) { Thread.sleep(forTimeInterval: seconds) }

    func key(_ key: XCUIKeyboardKey, _ modifiers: XCUIElement.KeyModifierFlags = [], times: Int = 1) {
        for _ in 0..<times { app.typeKey(key, modifierFlags: modifiers) }
    }

    func key(_ key: String, _ modifiers: XCUIElement.KeyModifierFlags = []) {
        app.typeKey(key, modifierFlags: modifiers)
    }

    override func setUp() {
        continueAfterFailure = true
        if let doc = env["SPIKE_DOC"] { app.launchArguments = [doc] }
        app.launch()
        step(4)
    }

    /// The end of the first paragraph, below the title bar.
    var firstParagraphEnd: XCUICoordinate { at(452, Double(env["A_PARA_Y"] ?? "258")!) }

    /// Escape is checked with idb (scripts/ios-idb.sh): XCUITest never sends
    /// it on the iPad simulator, not even to a plain SwiftUI text field.
    func testA1Arrows() {
        firstParagraphEnd.tap()
        step(2)
        app.typeText(" X")
        // A printable hardware key GPUI does not bind: the text system types it, once.
        key("y", .shift)
        key(.leftArrow, times: 2)
        app.typeText("|")
        step(); shot("a1-1-arrows-left")     // " |XY": the caret moved left twice
        key(.rightArrow, times: 2)
        app.typeText("!")
        step(); shot("a1-2-arrows-right")    // " |XY!"
        key(.leftArrow, .shift, times: 3)
        step(); shot("a1-3-shift-select")    // "XY!" selected
        key(.rightArrow)
        key(.home)
        app.typeText("^")
        key(.end)
        app.typeText("$")
        step(); shot("a1-4-home-end")
        key(.delete)                          // Backspace takes the "$"
        key(.home)
        key(.forwardDelete)                   // Forward delete takes the "^"
        step(); shot("a1-5-backspace-forward-delete")
        key(.downArrow)
        app.typeText("v")
        key(.upArrow, times: 2)
        app.typeText("^")
        step(); shot("a1-6-up-down")
        key(.leftArrow, .command)
        key(.rightArrow, [.command, .shift])
        step(); shot("a1-7-cmd-shift-right")
        key("f", .command)
        step(); shot("a1-8-cmd-f-find")
    }

    func testA2CommandB() {
        firstParagraphEnd.tap()
        step(2)
        key(.leftArrow, .shift, times: 4)    // "Mac."
        step(); shot("a2-0-selected")
        key("b", .command)
        step(); shot("a2-1-cmd-b-bold")
        key("i", .command)
        step(); shot("a2-2-cmd-i-italic")
        key("b", .command)
        step(); shot("a2-3-cmd-b-again")
    }

    func testA3TitleBarOpen() {
        shot("a3-0-title-bar")
        // "Open" in the title bar, under the status bar until this lane.
        at(CGFloat(Double(env["A_OPEN_X"] ?? "217")!), CGFloat(Double(env["A_OPEN_Y"] ?? "51")!)).tap()
        step(2); shot("a3-1-open-tapped")
        // "Export" opens its menu right under the bar.
        at(408, 51).tap()
        step(1.5); shot("a3-2-export-menu")
    }

    func testA4MenuBar() {
        firstParagraphEnd.tap()
        step(2)
        // Holding Command shows the shortcuts overlay.
        XCUIElement.perform(withKeyModifiers: .command) {
            self.step(2.5)
            self.shot("a4-1-command-held")
        }
        step()
        // The menu bar: iPadOS 26 shows it when the pointer reaches the top.
        log("menu bars: \(app.menuBars.count), items: \(app.menuBarItems.count)")
        for item in app.menuBarItems.allElementsBoundByIndex {
            log("menu bar item: \(item.title) \(item.label)")
        }
        at(516, 2).press(forDuration: 0.1, thenDragTo: at(516, 60))
        step(1.5); shot("a4-2-menu-bar")
        let file = app.menuBarItems["File"]
        if file.exists {
            file.tap()
            step(1.5); shot("a4-3-file-menu")
            for item in app.menuItems.allElementsBoundByIndex.prefix(40) {
                log("file menu item: \(item.title) \(item.label) enabled=\(item.isEnabled)")
            }
            key(.escape)
        }
        let format = app.menuBarItems["Format"]
        if format.exists {
            format.tap()
            step(1.5); shot("a4-4-format-menu")
            key(.escape)
        }
    }

    func testA5NewWindow() {
        firstParagraphEnd.tap()
        step(2)
        shot("a5-0-one-window")
        log("windows before: \(app.windows.count)")
        key("n", [.command, .alternate])
        step(5)
        log("windows after: \(app.windows.count)")
        shot("a5-1-second-window")
        // The second window opens the document too, so keys have a target.
        at(182, 300).tap()
        step(3)
        firstParagraphEnd.tap()
        step(2)
        shot("a5-2-second-window-document")
        // Close Window (Cmd-W) is not driven here: with two scenes up,
        // XCUITest's UI queries time out before it can send the key.
        // iPadOS brings both scenes back at the next launch, so the next
        // test class would start with two windows and its element queries
        // would time out. Relaunch and close the extra one (lane I, ENG-9448).
        app.terminate()
        app.launchEnvironment["MARKIE_UITEST_ACTIONS"] = "one-window@3"
        app.launch()
        step(6)
        shot("a5-3-back-to-one-window")
        app.terminate()
    }
}

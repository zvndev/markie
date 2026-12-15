import XCTest

/// iPad lane F (ENG-9433): the desktop UI fitted to touch. Walks the library,
/// the toolbar, the sidebar, Settings and each long-press menu by touch, and
/// saves a screenshot after each step to SPIKE_OUT, named `F-<test>-<step>`.
///
/// Taps land beside the drawn controls on purpose, inside the 44-point hit
/// area but outside the control, to show the area grew. Coordinates are points
/// on a 13-inch iPad Pro in portrait (1032 x 1376).
final class IpadFTouchFitTests: XCTestCase {
    let env = ProcessInfo.processInfo.environment
    lazy var app = XCUIApplication(bundleIdentifier: "com.zvn.markie.rs.ipadspike")

    func shot(_ name: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let data = XCUIScreen.main.screenshot().pngRepresentation
        try? data.write(to: URL(fileURLWithPath: out).appendingPathComponent("F-\(name).png"))
    }

    func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    func step(_ seconds: Double = 1.2) { Thread.sleep(forTimeInterval: seconds) }

    /// A long press, the way a finger opens a right-click menu.
    func longPress(_ x: CGFloat, _ y: CGFloat) { at(x, y).press(forDuration: 0.9) }

    override func setUp() {
        continueAfterFailure = true
        if let doc = env["SPIKE_DOC"] { app.launchArguments = [doc] }
        app.launch()
        step(4)
    }

    /// Somewhere that closes an open menu and holds nothing to tap.
    func dismiss() { at(700, 1300).tap(); step() }

    /// Recent: the card's actions and select circle show without hover, a
    /// tap beside them still hits them, and a long press opens the card menu.
    func testF1Library() {
        at(25, 191).tap()                  // the clock in the rail: Recent
        step(2); shot("1-1-recent")        // the card's ⋯ and select circle show, no hover needed
        at(275, 410).tap()                 // 19 points below the ⋯ (22 points), still on the card
        step(); shot("1-2-card-more-beside")
        dismiss()
        longPress(150, 300)                // a long press on the card
        step(); shot("1-3-card-long-press")
        dismiss()
        at(296, 242).tap()                 // 19 points right of the select circle (18 points)
        step(); shot("1-4-select-beside")
        at(277, 242).tap()                 // and on it, to clear the selection
        step()
    }

    /// The title bar and the format toolbar: buttons of 22 to 28 points take
    /// a tap beside them, and a tap leaves no tooltip behind.
    func testF2Toolbar() {
        at(25, 231).tap()                  // the library: the document opens beside it
        step(2)
        at(408, 67).tap()                  // 3 points below Export's drawn edge
        step(); shot("2-1-export-beside")
        at(408, 50).tap()                  // Export again closes its menu
        step()
        at(475, 50).tap()                  // Copy all, which has a tooltip on the Mac
        step(2.5); shot("2-2-no-tooltip")
        at(400, 240).doubleTap()           // select "document" in the first paragraph
        step()
        at(645, 110).tap()                 // 6 points below Bold's drawn edge
        step(); shot("2-3-bold-beside")
        at(645, 90).tap()                  // Bold again, to undo it
        step()
    }

    /// The library panel: row actions without hover, long-press menus on
    /// rows, Projects and Browse, and the panel's resize edge by finger.
    func testF3Sidebar() {
        at(25, 231).tap()                  // the library panel
        step(2); shot("3-1-library")       // the row's ⋯ shows without hover
        at(278, 399).tap()                 // 8 points below the row's ⋯ (20 points)
        step(); shot("3-2-row-more-beside")
        dismiss()
        longPress(110, 381)                // a long press on the row
        step(); shot("3-3-row-long-press")
        dismiss()
        at(309, 700).press(forDuration: 0.1, thenDragTo: at(430, 700))   // the 7-point resize edge
        step(); shot("3-4-panel-resized")
        at(424, 700).press(forDuration: 0.1, thenDragTo: at(303, 700))
        step()
        at(234, 156).tap()                 // 6 points below the Projects tab
        step(); shot("3-5-projects-beside")
        longPress(144, 469)                // a long press on a file in Unsorted
        step(); shot("3-6-projects-long-press")
        dismiss()
        at(234, 136).tap()                 // back to Recent
        step()
        at(25, 271).tap()                  // Browse
        step(2)
        at(100, 230).tap()                 // Home in the folder tree
        step()
        at(393, 251).tap()                 // the Documents/Markie folder
        step(2)
        longPress(393, 251)                // a long press on a document row
        step(); shot("3-7-browse-long-press")
        dismiss()
        at(946, 251).tap()                 // 7 points left of the row's star (26 points)
        step(); shot("3-8-star-beside")
        at(966, 251).tap()                 // and on it, to unstar
        step()
    }

    /// Settings: the account button, tabs, a switch and the close button
    /// take taps beside them.
    func testF4Settings() {
        at(25, 191).tap()                  // Recent first: the editor lets go of the keyboard
        step(2)
        at(45, 1351).tap()                 // 3 points right of the account avatar (32 points)
        step(2); shot("4-1-account-from-avatar")
        at(838, 460).tap()                 // 3 points right of the sheet's close button
        step(); shot("4-2-closed-beside")
        at(45, 1351).tap()
        step(2)
        at(318, 517).tap()                 // 3 points below the sheet's Appearance tab: opens Settings
        step(2); shot("4-3-settings-beside")
        at(454, 537).tap()                 // 3 points below Settings' Agents tab
        step(); shot("4-4-agents-beside")
    }
}

import XCTest

/// iPad agent E (ENG-9432): print, spell check, Face ID, the Keychain, sign-in,
/// the markie-rs:// link, the share sheet, About and what iPad hides.
///
/// GPUI draws no accessibility tree and gpui_ios sends no key events yet, so
/// commands reach the app through `MARKIE_RS_IOS_PROBE` (crates/markie-app/src/ios/probe.rs)
/// and taps at points on a 13-inch iPad Pro in portrait (1032 x 1376).
/// Run with: MARKIE_UITEST_CLASS=MarkieSystemServicesTests scripts/ios-uitest.sh <out-dir> [test]
final class MarkieSystemServicesTests: XCTestCase {
    let env = ProcessInfo.processInfo.environment
    lazy var app = XCUIApplication(bundleIdentifier: "com.zvn.markie.rs.ipadspike")
    let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")

    func shot(_ name: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        let data = XCUIScreen.main.screenshot().pngRepresentation
        try? data.write(to: URL(fileURLWithPath: out).appendingPathComponent("\(name).png"))
    }

    func at(_ x: CGFloat, _ y: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: x, dy: y))
    }

    func step(_ seconds: Double = 1.5) { Thread.sleep(forTimeInterval: seconds) }

    /// Launches with the services document and the probe steps, then closes
    /// the first-run welcome if it is up ("Skip for now").
    func launch(probe: [String] = [], doc: Bool = true) {
        app.terminate()
        if doc, let path = env["SERVICES_DOC"] { app.launchArguments = [path] } else { app.launchArguments = [] }
        app.launchEnvironment = probe.isEmpty ? [:] : ["MARKIE_RS_IOS_PROBE": probe.joined(separator: ",")]
        app.launch()
        step(3)
    }

    /// The first-run welcome, closed once ("Skip for now"); it stays closed.
    func testE0Welcome() {
        launch()
        at(614, 789).tap()
        step(1)
    }

    override func setUp() {
        continueAfterFailure = true
    }

    func testE1Print() {
        launch(probe: ["action:markie::Print"])
        step(8)              // markie-export makes the PDF first
        shot("e1-print-sheet")
    }

    func testE2Spell() {
        launch()
        at(700, 180).tap()   // into the document, so the editor checks it
        step(3)
        shot("e2-spell")
    }

    func testE4KeychainWrite() {
        launch(probe: ["keychain-write"], doc: false)
        step(0.5)            // the notice shows about 2 s after launch, then fades
        shot("e4-1-keychain-written")
        app.terminate()
        step(2)
        launch(probe: ["keychain-read"], doc: false)
        step(0.5)
        shot("e4-2-keychain-after-relaunch")
    }

    func testE5SignInSheet() {
        launch(probe: ["action:markie::OpenAccount"], doc: false)
        step(3)
        at(278, 735).tap()   // "Server updated? Turn them on": the browser sign-in buttons
        step(1)
        shot("e5-1-account")
        at(516, 655).tap()   // Continue with Google
        step(3)
        shot("e5-2-consent")
        let allow = springboard.buttons["Continue"]
        if allow.waitForExistence(timeout: 5) { allow.tap() }
        step(6)
        shot("e5-3-sign-in-sheet")
    }

    /// Asks the shell (rust/scripts/ios-face-match.sh) to match a face on the
    /// simulator, by leaving a file it watches for.
    func requestFaceMatch(_ name: String) {
        let out = env["SPIKE_OUT"] ?? NSTemporaryDirectory()
        try? name.write(toFile: (out as NSString).appendingPathComponent("face-match.request"), atomically: true, encoding: .utf8)
    }

    /// Face ID for the vault. The probe creates the vault and turns Face ID on
    /// (GPUI's fields cannot be typed into by touch yet); the shell matches the
    /// face; a relaunch then offers Face ID to unlock.
    func testE3Vault() {
        launch(probe: ["vault-create"], doc: false)
        at(26, 320).tap()    // the lock in the rail: the vault
        step(1.5)
        shot("e3-1-face-id-enrol")
        requestFaceMatch("enrol")
        step(4)
        shot("e3-2-enrolled")
        launch(doc: false)
        at(26, 320).tap()
        step(2)
        shot("e3-3-unlock-offer")
        at(542, 354).tap()   // Unlock with Face ID
        step(1)
        shot("e3-4-face-id-unlock")
        requestFaceMatch("unlock")
        step(4)
        shot("e3-5-unlocked")
    }

    /// A markie-rs:// link from outside the app (Info.plist CFBundleURLTypes):
    /// iOS asks to open Markie RS, and the scene hands the link to on_open_urls.
    /// A `doc` link while signed out shows Markie's own answer.
    func testE6Link() {
        launch(doc: false)
        XCUIDevice.shared.system.open(URL(string: "markie-rs://doc?id=ipad-link-test")!)
        let open = springboard.buttons["Open"]
        if open.waitForExistence(timeout: 5) {
            shot("e6-1-open-in-markie")
            open.tap()
        }
        step(1.5)
        shot("e6-2-link-arrived")
    }

    func testE7Reveal() {
        launch(probe: ["action:markie::RevealDocument"])
        step(4)
        shot("e7-share-sheet")
    }

    func testE8About() {
        launch(probe: ["action:markie::ShowAbout"], doc: false)
        step(3)
        shot("e8-about")
    }

    func testE9Settings() {
        launch(probe: ["action:markie::OpenSettings"], doc: false)
        step(3)
        shot("e9-1-settings")
        at(392, 514).tap()   // Files
        step(2)
        shot("e9-2-files")
        at(531, 639).tap()   // Advanced (the dialog shrinks on Files)
        step(2)
        shot("e9-4-advanced")
    }
}

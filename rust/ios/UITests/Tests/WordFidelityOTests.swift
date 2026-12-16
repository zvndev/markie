import XCTest

/// Word fidelity harness, Markie's half (ENG-9515, lane O). For every Word
/// file in the list, launches Markie RS on it with white paper, at 75% zoom
/// and with nothing focused (so no on-screen keyboard), then shoots the
/// screen. A long page is shot again after a precise scroll of `WF_STEP`
/// points per screen. rust/scripts/ios-word-fidelity.sh writes the list,
/// seeds the files in Markie's own Documents/Markie/word-fidelity folder and
/// runs this; rust/scripts/word-fidelity/harness.py pairs the shots with
/// LibreOffice's pages. Commands reach the app through the launch probe
/// (MARKIE_RS_IOS_PROBE, crates/markie-app/src/ios/probe.rs).
final class WordFidelityOTests: XCTestCase {
    let env = ProcessInfo.processInfo.environment
    lazy var app = XCUIApplication(bundleIdentifier: "com.zvn.markie.rs.ipadspike")

    override func setUpWithError() throws {
        // Skipped in the one-run suite (ios-uitest-all.sh), which seeds no list.
        guard env["WF_LIST"] != nil, env["WF_OUT"] != nil else {
            throw XCTSkip("no Word fidelity list (run scripts/ios-word-fidelity.sh)")
        }
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// One launch per screen: the probe steps run 2 s after launch and
    /// 1.5 s apart, so the wait covers them and one more frame.
    func shoot(_ path: String, scroll: Int, to file: URL) throws {
        // Zoom is kept between launches, so reset it, then 100% -> 90% -> 75%.
        var steps = ["action:markie_word::ViewLightPaper", "action:markie::ZoomReset", "action:markie::ZoomOut", "action:markie::ZoomOut", "blur"]
        if scroll > 0 { steps.append("scroll:\(scroll)") }
        app.terminate()
        app.launchArguments = [path]
        app.launchEnvironment = ["MARKIE_RS_IOS_PROBE": steps.joined(separator: ",")]
        app.launch()
        Thread.sleep(forTimeInterval: 2.0 + 1.5 * Double(steps.count) + 2.0)
        XCTAssertEqual(app.state, .runningForeground, "Markie closed on \(path)")
        try XCUIScreen.main.screenshot().pngRepresentation.write(to: file)
    }

    func testRenderEveryFile() throws {
        let out = URL(fileURLWithPath: env["WF_OUT"]!)
        let step = Int(env["WF_STEP"] ?? "1000") ?? 1000
        let list = try String(contentsOfFile: env["WF_LIST"]!, encoding: .utf8)
        // Each line: <path in the app's container> TAB <name> TAB <screens>.
        for line in list.split(separator: "\n") where !line.isEmpty {
            let fields = line.split(separator: "\t").map(String.init)
            guard fields.count == 3, let screens = Int(fields[2]) else { continue }
            for k in 0..<max(screens, 1) {
                try shoot(fields[0], scroll: k * step, to: out.appendingPathComponent("\(fields[1])-s\(k + 1).png"))
            }
        }
    }
}

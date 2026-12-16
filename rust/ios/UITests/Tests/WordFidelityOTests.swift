import XCTest

/// Word fidelity harness, Markie's half (ENG-9515, lane O). For every Word
/// file in the list, launches Markie RS on it with white paper, at 75% zoom
/// and with nothing focused (so no on-screen keyboard), then shoots the
/// screen. A long page is shot again after each precise scroll of
/// `WF_STEP` points, all in one launch. rust/scripts/ios-word-fidelity.sh writes the list,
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

    /// One launch per file. The probe runs its first step 2 s after launch
    /// and each later one 1.5 s after the last (plus any `sleep:`), so the
    /// test knows when every scroll lands and shoots between them: after the
    /// setup, then after each scroll of `step` points.
    func shoot(_ path: String, name: String, screens: Int, step: Int, into out: URL) throws {
        // Zoom is kept between launches, so reset it, then 100% -> 90% -> 75%.
        var steps = ["action:markie_word::ViewLightPaper", "action:markie::ZoomReset", "action:markie::ZoomOut", "action:markie::ZoomOut", "blur", "sleep:700"]
        for _ in 1..<max(screens, 1) { steps += ["scroll:\(step)", "sleep:700"] }
        // When each step runs, from the app's start.
        var at = 2.0
        var times: [Double] = []
        for s in steps {
            times.append(at)
            at += 1.5 + (s.hasPrefix("sleep:") ? (Double(s.dropFirst(6)) ?? 0) / 1000 : 0)
        }
        app.terminate()
        app.launchArguments = [path]
        app.launchEnvironment = ["MARKIE_RS_IOS_PROBE": steps.joined(separator: ",")]
        app.launch()
        // launch() returns once the app is idle, about a second after it starts.
        let started = Date().addingTimeInterval(-1.0)
        for k in 0..<max(screens, 1) {
            // Screen k sits between its scroll (the setup's blur for k = 0) and the next scroll.
            let settled = times[k == 0 ? 4 : 4 + 2 * k]
            let next = k + 1 < screens ? times[6 + 2 * k] : settled + 3.7
            let target = settled + (next - settled) * 0.6
            let wait = started.addingTimeInterval(target).timeIntervalSinceNow
            if wait > 0 { Thread.sleep(forTimeInterval: wait) }
            XCTAssertEqual(app.state, .runningForeground, "Markie closed on \(path)")
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: out.appendingPathComponent("\(name)-s\(k + 1).png"))
        }
    }

    func testRenderEveryFile() throws {
        let out = URL(fileURLWithPath: env["WF_OUT"]!)
        let step = Int(env["WF_STEP"] ?? "1000") ?? 1000
        let list = try String(contentsOfFile: env["WF_LIST"]!, encoding: .utf8)
        // Each line: <path in the app's container> TAB <name> TAB <screens>.
        for line in list.split(separator: "\n") where !line.isEmpty {
            let fields = line.split(separator: "\t").map(String.init)
            guard fields.count == 3, let screens = Int(fields[2]) else { continue }
            try shoot(fields[0], name: fields[1], screens: screens, step: step, into: out)
        }
    }
}

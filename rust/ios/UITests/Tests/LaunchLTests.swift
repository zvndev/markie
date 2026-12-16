import XCTest

/// iPad lane L (ENG-9511): every launch draws.
///
/// The black launch: after a kill, iPadOS reports the killed session discarded
/// and connects the next launch's session under the same identifier. When that
/// report came after the connect, gpui_ios closed the launch window, and the
/// scene stayed black with nothing left to draw it. gpui_ios now never closes a
/// connected session on a discard, and opens the launch window only in a scene
/// that is on screen (vendor/gpui-pre-ios/src/scene_support.rs).
///
/// `GPUI_IOS_TEST_LATE_DISCARD` makes gpui_ios deliver that late discard on
/// purpose, so these tests hit the order every time instead of now and then.
/// A Home press before a kill leaves every scene session over, as when iPadOS
/// ends Markie in the background, so L2 launches with leftovers every time.
/// tearDown sets `GPUI_IOS_TEST_FORGET_SESSIONS` so the tests after these
/// start with none. Each launch's gpui_ios trace is read back to check which
/// scene took the launch. Screenshots of a launch that stays black land in
/// SPIKE_OUT as `L-<test>-black-<n>.png`, with the trace beside them.
final class LaunchLTests: XCTestCase {
    let env = ProcessInfo.processInfo.environment
    lazy var app = XCUIApplication(bundleIdentifier: "com.zvn.markie.rs.ipadspike")

    var out: URL { URL(fileURLWithPath: env["SPIKE_OUT"] ?? NSTemporaryDirectory()) }

    func log(_ line: String) {
        let url = out.appendingPathComponent("launch-l.log")
        let text = line + "\n"
        if let handle = try? FileHandle(forWritingTo: url) {
            handle.seekToEndOfFile(); handle.write(text.data(using: .utf8)!); try? handle.close()
        } else {
            try? text.write(to: url, atomically: true, encoding: .utf8)
        }
    }

    func step(_ seconds: Double = 1.5) { Thread.sleep(forTimeInterval: seconds) }

    /// The app's data folder, from SPIKE_DOC (<data>/Documents/Markie/iPad-spike.md).
    var dataFolder: URL? {
        env["SPIKE_DOC"].map { URL(fileURLWithPath: $0).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent() }
    }

    var trace: URL? { dataFolder?.appendingPathComponent("tmp/gpui-ios-trace.log") }

    func traceText() -> String { trace.flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? "" }

    /// The mean brightness (0 to 255) of the middle of the screen. Markie
    /// draws a near-white page; a window that never drew is black.
    func brightness(_ image: UIImage) -> Double {
        guard let cg = image.cgImage else { return 0 }
        let rect = CGRect(x: cg.width / 10, y: cg.height / 4, width: cg.width * 8 / 10, height: cg.height * 6 / 10)
        guard let crop = cg.cropping(to: rect) else { return 0 }
        // A small copy is enough for a mean.
        let width = 64, height = 64
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let context = CGContext(data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        context?.draw(crop, in: CGRect(x: 0, y: 0, width: width, height: height))
        var total = 0.0
        for i in stride(from: 0, to: pixels.count, by: 4) {
            total += (Double(pixels[i]) + Double(pixels[i + 1]) + Double(pixels[i + 2])) / 3
        }
        return total / Double(width * height)
    }

    /// Launches Markie with SPIKE_DOC and waits up to `timeout` seconds for
    /// its window to draw. Returns the seconds it took, or nil if it stayed
    /// black. The trace starts empty, so it holds this launch only.
    func launchAndWaitForDrawing(_ environment: [String: String] = [:], timeout: Double = 15) -> Double? {
        app.terminate()
        if let trace { try? FileManager.default.removeItem(at: trace) }
        var environment = environment
        environment["MARKIE_IOS_TRACE"] = "1"
        app.launchEnvironment = environment
        if let doc = env["SPIKE_DOC"] { app.launchArguments = [doc] }
        let started = Date()
        app.launch()
        while Date().timeIntervalSince(started) < timeout {
            if brightness(XCUIScreen.main.screenshot().image) > 120 { return Date().timeIntervalSince(started) }
            step(0.5)
        }
        return nil
    }

    /// Saves the evidence of a launch that stayed black.
    func keepBlack(_ name: String) {
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: out.appendingPathComponent("\(name).png"))
        try? traceText().write(to: out.appendingPathComponent("\(name).trace"), atomically: true, encoding: .utf8)
    }

    /// The scene sessions iPadOS had for Markie when this launch began, by
    /// identifier. The trace line reads
    /// `app launch, open sessions ["<id> connected", "<id> not connected"]`.
    func openSessionsAtLaunch() -> [String] {
        guard let line = traceText().split(separator: "\n").first(where: { $0.hasPrefix("app launch, open sessions") }) else { return [] }
        return line.components(separatedBy: "\"").enumerated()
            .filter { $0.offset % 2 == 1 }
            .compactMap { $0.element.split(separator: " ").first.map(String.init) }
    }

    /// The sessions named in the trace's lines that start with `prefix`.
    func sessions(_ prefix: String) -> [String] {
        traceText().split(separator: "\n").filter { $0.hasPrefix(prefix) }
            .compactMap { $0.dropFirst(prefix.count).split(separator: " ").first.map(String.init) }
    }

    override func setUp() {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// Back to one window and no leftover sessions, for the tests after
    /// this one: iPadOS can bring a leftover back as a second scene at a later
    /// launch (ios_uitest.rs).
    override func tearDown() {
        _ = launchAndWaitForDrawing(["MARKIE_UITEST_ACTIONS": "one-window@2", "GPUI_IOS_TEST_FORGET_SESSIONS": "1"])
        step(4)
        app.terminate()
    }

    /// 1. A late discard of the launch's own session leaves the launch window
    /// up: it draws, and the trace shows the session kept.
    func testL1LateDiscardKeepsTheLaunchWindow() {
        let drew = launchAndWaitForDrawing(["GPUI_IOS_TEST_LATE_DISCARD": "1"])
        if drew == nil { keepBlack("L-1-black") }
        XCTAssertNotNil(drew, "the launch drew after its session was reported discarded")
        let text = traceText()
        log("L1: drew \(drew.map { String(format: "%.1f s", $0) } ?? "never"); trace has the late discard: \(text.contains("test: late discard"))")
        XCTAssertTrue(text.contains("kept connected session"), "gpui_ios kept the connected session: \(text.suffix(400))")
    }

    /// 2. Leftover scene sessions never take the launch. Odd launches follow
    /// a background kill: Home, then the kill, as when iPadOS ends Markie in
    /// the background. iPadOS keeps every session then, so the launch begins
    /// with the second window's session, and any later ones, left over. Odd
    /// launches also get the late discard. Even launches follow a plain kill,
    /// after which iPadOS discards the front session in its own time. Every
    /// launch draws, and its window opens in the scene on screen. Every fifth
    /// launch opens another window. L_LAUNCHES sets how many launches (4 by
    /// default; docs/rust-port/IPAD-SPIKE.md has a run of 100).
    func testL2LeftoverSceneNeverTakesTheLaunch() {
        let launches = Int(env["L_LAUNCHES"] ?? "") ?? 4
        // The second window opens 2 s in.
        XCTAssertNotNil(launchAndWaitForDrawing(["MARKIE_UITEST_ACTIONS": "new-window@2"]), "the first launch draws")
        step(5)
        var black = 0, elsewhere = 0, withLeftover = 0
        for n in 1...launches {
            let background = n % 2 == 1
            if background {
                XCUIDevice.shared.press(.home)
                step(3)
            }
            var environment = background ? ["GPUI_IOS_TEST_LATE_DISCARD": "1"] : [:]
            if n % 5 == 0 { environment["MARKIE_UITEST_ACTIONS"] = "new-window@2" }
            let drew = launchAndWaitForDrawing(environment)
            step(1)
            let launchedIn = sessions("launch in scene ")
            let active = Set(sessions("scene active "))
            let inFront = launchedIn.count == 1 && active.contains(launchedIn[0])
            if !inFront { elsewhere += 1 }
            // A leftover: a session open when the launch began that the
            // launch window did not go to.
            let open = openSessionsAtLaunch()
            let leftovers = open.filter { !launchedIn.contains($0) }
            if !leftovers.isEmpty { withLeftover += 1 }
            let kind = background ? " after a background kill, with a late discard" : ""
            if let drew {
                log("L2 launch \(n)\(kind): \(open.count) sessions open at launch, \(leftovers.count) left over, drew after \(String(format: "%.1f", drew)) s, launch scene \(launchedIn), active \(active.sorted())")
            } else {
                black += 1
                log("L2 launch \(n)\(kind): BLACK")
                keepBlack("L-2-black-\(n)")
            }
        }
        log("L2: \(black) black and \(elsewhere) launched out of sight, of \(launches) launches, \(withLeftover) with a session left over")
        XCTAssertGreaterThan(withLeftover, 0, "a launch began with another window's session left over")
        XCTAssertEqual(black, 0, "every launch drew its window (\(black) of \(launches) stayed black)")
        XCTAssertEqual(elsewhere, 0, "every launch window opened in the scene on screen")
    }
}

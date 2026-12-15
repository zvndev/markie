import XCTest

/// Lane D (storage, iCloud Drive, the Darkmown web view): steps that need a
/// touch. They run with the spike's setUp, which launches Markie RS with
/// SPIKE_DOC. Points are for a 13-inch iPad Pro in portrait (1032 x 1376).
extension MarkieSpikeTests {
    /// The Recent list, then the card at SPIKE_ROW_X, SPIKE_ROW_Y (default the first).
    func testD1Recent() {
        at(25, 158).tap()          // the clock icon: recent documents
        step(2); shot("d1-1-recent")
        let x = CGFloat(Double(env["SPIKE_ROW_X"] ?? "") ?? 183)
        let y = CGFloat(Double(env["SPIKE_ROW_Y"] ?? "") ?? 307)
        at(x, y).tap()
        step(3); shot("d1-2-opened")
    }

    /// The web view follows its pane through a rotation and back.
    func testD2RotateWebView() {
        shot("d2-0-portrait")
        XCUIDevice.shared.orientation = .landscapeLeft
        step(3); shot("d2-1-landscape")
        XCUIDevice.shared.orientation = .portrait
        step(3); shot("d2-2-portrait-again")
    }
}

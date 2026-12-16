import XCTest

/// ENG-9513 fix 4: lane H's `testHSaveWalk` once put the first letter typed
/// after an outside change at the paragraph's end and the rest at the end of
/// the title. It was a tap held back by UIKit's text gestures, so the first
/// key went to the old caret (window.rs, `release_lifted_tap`).
/// This repeats that walk once for each wait, around the 1 s disk poll, and
/// checks every round types " Mine." whole, in one place. Where depends on
/// whether the "changed on disk" strip has moved the page yet: the title once
/// it has, the first paragraph before. Before the fix, 2 of 7 rounds lost the
/// space to the old caret. Run it with MARKIE_IOS_TRACE=1 to
/// see which taps went to GPUI and which to UIKit's text interaction:
///   scripts/ios-uitest-editors.sh <out-dir> testNTypeAfterOutsideChange
extension MarkieSpikeTests {
    func testNTypeAfterOutsideChange() {
        guard let url = fixture("editors.md") else { return XCTFail("SPIKE_DOC is not set") }
        let original = fileText("editors.md")
        // Waits between the outside write and the tap, around the 1 s disk
        // poll, so the "changed on disk" strip sometimes lands mid-tap.
        let waits = [0.2, 0.5, 0.8, 1.0, 1.2, 1.5, 4]
        let trace = dataFolder.map { $0.appendingPathComponent("tmp/gpui-ios-trace.log").path }
        for (index, wait) in waits.enumerated() {
            let round = index + 1
            try? original.write(to: url, atomically: true, encoding: .utf8)
            open("editors.md")
            at(668, 240).tap()
            step()
            app.typeText(" Typed on iPad.")
            step(3)
            let saved = fileText("editors.md")
            try? (saved + "\nA line written by another app.\n").write(to: url, atomically: true, encoding: .utf8)
            step(wait)
            let traceBefore = trace.flatMap { try? String(contentsOfFile: $0, encoding: .utf8) }?.count ?? 0
            at(668, 240).tap()
            app.typeText(" Mine.")
            step(2)
            shot("n-\(round)-typed")
            let all = copyAll()
            let lines = all.split(separator: "\n", omittingEmptySubsequences: false)
            let mine = lines.filter { $0.contains("Mine") || $0.contains("ine.") || $0.contains("iPad. M") || $0.contains("iPad M") }
            log("N round \(round), wait \(wait) s: \(mine.map { String($0) })")
            XCTAssertEqual(all.components(separatedBy: " Mine.").count - 1, 1, "round \(round), wait \(wait) s: \" Mine.\" typed whole, once")
            if let trace, let text = try? String(contentsOfFile: trace, encoding: .utf8) {
                let tail = String(text.dropFirst(traceBefore))
                let keep = tail.split(separator: "\n").filter { !$0.contains("frame") }.prefix(40)
                log(keep.joined(separator: "\n"))
            }
        }
    }
}

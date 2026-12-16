import XCTest

/// iPad lane M (ENG-9512): the Word view at fixed places, so two builds can
/// be compared pixel for pixel. `scripts/ios-word-pixels.sh` copies the
/// fixture into Documents/Markie and runs this with M_PIXELS_FILE set. Every
/// place is reached by taps, on the scrollbar's track and on the toolbar's
/// zoom buttons, never by a swipe, so each run lands on the same offset. No
/// keys: on the simulator, after taps on the track, ⌘↓ and ⌘- often never
/// reach the Word view, in the old build as in the new (testHPerf's "3-end"
/// shot shows ⌘↓ leaving the view where it is).
/// Coordinates are points on a 13-inch iPad Pro in portrait (1032 x 1376).
extension MarkieSpikeTests {
    func testMWordPixels() throws {
        // Run by scripts/ios-word-pixels.sh only; the whole suite skips it.
        guard let name = env["M_PIXELS_FILE"], !name.isEmpty, let path = fixture(name)?.path else {
            throw XCTSkip("M_PIXELS_FILE is not set (scripts/ios-word-pixels.sh sets it)")
        }
        // A tap on the scrollbar's track below its thumb pages down one view
        // height (the Word view's `scrollbar`), so N taps land on one offset.
        func pageDown(_ times: Int) {
            for _ in 0..<times { at(1029, 1250).tap() }
        }
        // The toolbar's zoom-out and zoom-in buttons, either side of the zoom.
        func zoom(out: Bool, _ times: Int) {
            for _ in 0..<times { at(out ? 164 : 234, 90).tap(); step(0.5) }
        }
        app.terminate()
        app.launchArguments = [path]
        app.launch()
        // Long enough for the sheet to have measured every block.
        step(8)
        shot("m-1-top")
        pageDown(19)
        step(3); shot("m-2-middle")
        zoom(out: false, 2)
        step(3); shot("m-3-zoom-in-middle")
        pageDown(15)
        step(3); shot("m-4-zoom-in-lower")
        // Zooming out keeps the offset, which is past the shorter sheet's
        // end, so the view rests at the end.
        zoom(out: true, 4)
        step(3); shot("m-5-zoom-out-end")
    }
}

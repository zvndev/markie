# Editors on iPad: the editor audit on the iPad simulator

Lane H, [ENG-9447](https://gocircular.dev/s/m9vq774), under [ENG-9427](https://gocircular.dev/s/76fv2ca). Date: 2026-12-15. Branch `ipad/audit-editors`, from `rust/ipad` at 4ac5cc89. Simulator: a headless iPad named "Markie iPad H", 1032 by 1376 points in portrait, with no hardware keyboard attached, so the on-screen keyboard shows.

Every row of [AUDIT-EDITORS.md](../AUDIT-EDITORS.md) is scored here on iPad against Markie RS on the Mac. That is 84 scored rows in sections 7, 7a, 7b, 8, 9, 13 and 24, plus the unscored CodeMirror key table. The Mac's own score stands: a row the Mac fails (7.4, by Kirby's choice) scores "works" here when the iPad does the same as the Mac.

## Summary

| Score | Rows |
|---|---|
| Works, as on the Mac | 70 |
| Fixed in this lane | 11 (7.2, 7.5, 7.12, 7.18, 7.24, 7.25, 7.27, 7.29, 8.1, 8.15, 9.4) |
| Gap left, with an estimate | 1 (24.1, the link hover card) |
| Not on iPad by design | 0 |
| Needs a real iPad | 2 (8.6 and its group 8.0: pinch is fixed, but the simulator cannot pinch in) |
| Total | 84 |

Rows are counted once, by their worst open item, so 8.6 counts under "needs a real iPad" though H2 fixed it. Groups follow their children. The fixed rows work now. Seven fixes (H1 to H7) cover the eleven fixed rows and 8.6, each with a UI test that passes.

### Gaps left

| Gap | Rows | Estimate (agent time) |
|---|---|---|
| Link preview cards need hover. gpui_ios sends no pointer hover, so a trackpad or mouse on an iPad never shows the card. Fix: a `UIHoverGestureRecognizer` on the window's view that sends GPUI mouse moves, then a check that hover styles in every lane still behave. Not done here: it changes hover for the whole app, not only the editors, and XCUITest cannot hover on iPad, so nothing here could check it. A finger never hovers and the Mac has no touch screen, so the card is owed only to a pointer | 24.1 | 0.5 day, plus a real iPad with a trackpad to check it |

Word documents used to redraw every paragraph on every frame: 47 ms a frame at 50 pages, about 490 ms at 500. Lane M, [ENG-9512](https://gocircular.dev/s/tkjbjg6), fixed that in the shared Word view, so it is no longer a gap. See "Large files".

### Needs a real iPad

- A trackpad pinch and a two-finger pinch on glass (8.6). The simulator's synthetic pinch-out zooms as it should. Its pinch-in never arrives, so zooming back out by pinch, and the feel of the step size, need a hand.
- Hover with a trackpad or mouse (24.1), once hover is built.
- A hardware keyboard's ⌫ with ⌥ or ⌘ (7.27 key table). XCUITest's synthetic ⌫ and Return never reach the app on the simulator (no press and no text arrive), and idb sends no modifiers. The bindings are the Mac's (fix H6), and the plain ⌫ was checked with idb.
- Typing feel and the on-screen keyboard's autocorrect over a long session.

## What this lane fixed

Each fix is gated on iOS. The Mac build compiles, and the Mac tests pass: markie-app 401 and markie-editor 76, gpui-base 1,719 with `--features test-support`. One new Mac test was added, `backspace_removes_markup_mid_list`. The gpui_ios host tests pass (18). The earlier lanes' UI tests all pass on the same simulator build: the spike's 0 to 7, A1 to A5, B1 to B4, C1 to C3, D1 and D2, E0 to E9, F1 to F4 and G1 to G9. Screenshots are in this folder with an `H-` prefix. The UI tests are in `rust/ios/UITests/Tests/EditorsHTests.swift`, run by `rust/scripts/ios-uitest-editors.sh`.

| Fix | Rows | What was wrong on iPad | Change | Test and screenshot |
|---|---|---|---|---|
| H1. Leaving the app saves | 9.4 | iOS never quits an app. It suspends it, autosave's timer with it, and may end it later without a word. Edits in the last second before leaving were only in the crash draft, and the next launch showed "Markie recovered unsaved changes" | `workspace.rs`: the app's Inactive, Background and Disconnected phases run the same flush as closing a window on the Mac | `testH1SavesOnLeaving`: the file holds the typing 0.6 s after it, before autosave's one-second wait ran out. `H-1-saved-on-leaving.png` |
| H2. Pinch to zoom | 8.6 | gpui_ios had no pinch. A two-finger pinch did nothing | gpui_ios: a `UIPinchGestureRecognizer` sends GPUI `PinchEvent`s with AppKit's magnification, the ratio to the last scale minus one, so the steps multiply to the whole pinch. The workspace's pinch handler (Electron's `createPinchZoom`: a step per 60 units within 220 ms) was already there | `testH2PinchZooms`: pinching out zooms in one step, as one 3x trackpad pinch does on the Mac. XCUITest's pinch-in reaches no pinch recognizer on the simulator at all, so the way back is covered by the host tests and needs a real iPad. `H-2-pinched-out.png` |
| H3. A picture's corner takes a finger | 8.1, 8.15 | The resize corners listened for the mouse only, and a finger never moves the mouse. Worse, a selected picture reported its frame to UIKit as selected text, so UIKit put its selection handles on the top-left and bottom-right corners and took every touch near them | `render.rs`: each corner also takes a finger drag 32 points around it (lane F's `on_touch_drag`, now grown both ways for a small square) and writes `<img width>` as the pointer does. `ios_input.rs`: a picture selected on its own reports no selection rects, so UIKit draws no handles over the Mac's frame and corners. gpui_ios `hit_test`: a selection with no rects has no handles for UIKit to keep a touch for | `testH3ImageCornerTakesAFinger`: a 120-point drag of the bottom-right corner writes `<img ... width="356">`. `H-3-image-resized.png` |
| H4. A CSV column edge takes a finger | 7.12, 7.18 | Column resize listened for the mouse only | `csv_table.rs`: the edge takes a finger drag 24 points wide | `testH4CsvColumnTakesAFinger`: after the drag, column A covers the point where B2 was. `H-4-csv-column-resized.png` |
| H5. Return in a field, and no stray line break | 7.2, 7.24, 7.28 | A hardware Return in Go to Line went to the line and then typed a line break into the document: a single-line field lets Enter propagate, and gpui_ios passed every unhandled key on to UIKit. The on-screen keyboard's Return arrived as text and did nothing in a field | gpui_ios: Return is always GPUI's, as on the Mac, where AppKit turns it into `insertNewline:` and nothing is typed for it. The on-screen Return becomes the same Enter key | `testH5ReturnInAField`, and a hardware Return sent with idb. `H-5-went-to-line.png` |
| H6. Mac keys in Source | 7.5, 7.25, 7.27, key table | gpui-base bound its Mac keys (⌘Z, ⌘←→, ⌥←→, ⌥⌫, ⌘⌫, ⌘A/C/V/X, ⌘F, ⌘↵ and more) for macOS only, so on iPad Source had the Windows and Linux Control set: ⌘Z did not undo in Source | gpui-base: iOS takes the macOS key tables in `input/base/state.rs`, `text/state.rs` and `root.rs` | `testH6MacKeysInSource`: ⌥⇧← by word, ⌘← and ⌘→, ⌘Z. `H-6-mac-keys-in-source.png` |
| H7. The on-screen Delete and Tab are keys | 7.29, key table | The on-screen keyboard's ⌫ and Tab arrive as text edits. ⌫ after a new list item's marker deleted one space instead of the marker, and Tab typed a tab character instead of indenting. The keyboard also selects the character it is about to delete, which made Backspace a selection delete | gpui_ios: ⌫ and Tab reach GPUI as the Backspace and Tab keys first, as on the Mac; a one-character keyboard selection becomes a caret first | `testH7OnScreenDeleteAndTab`. `H-7-on-screen-delete-and-tab.png` |

## Large files

Measured on the simulator with a release build (`cargo build --release`), one run per file, by `rust/scripts/ios-perf-large.sh` and `testHPerf`. The simulator runs on the Mac's own CPU, so these numbers say whether the iPad code paths cost more than the Mac's, not how fast a real iPad is. The Mac's numbers are from [PERF.md](../PERF.md), taken under a load average of 230 to 530 on 18 cores, so they run high.

What each column means:

- **Open**: Markie's `open` event, from the start of `open_path` to the painted frame. The Mac's column is PERF.md's "editable" time (first paint plus the first keystroke's frame) for the large files, and its "open work" for the rest.
- **Key**: a hardware key press to the end of the frame it painted (`key`): ⇧↓ ten times, ⌘A, ←, ⌘↓, then ⌘Z twenty times. Median, with the worst in brackets.
- **Scroll frame**: the main thread's cost of each frame during three fast swipes (`scroll_frame`). Median.
- **Typed character**: gpui_ios's `insertText:` for one on-screen character, the editor's whole edit included. Median.

| File | Open, iPad | Open, Mac | Key, iPad | Key, Mac | Scroll frame, iPad | Scroll frame, Mac | Typed character, iPad |
|---|---|---|---|---|---|---|---|
| 1 MB .md | 39 | 78.7 | 1.6 (3.0) | 1.0 | 1.6 | 1.4 | 0.3 |
| 1 MB .txt | 29 | 50.8 | 1.1 (2.5) | 0.7 | 1.0 | 1.2 | 0.1 |
| 10 MB .md | 56 | 98.9 | 1.7 (2.7) | 0.9 | 1.7 | 1.6 | 0.9 |
| 10 MB .txt | 47 | 98.5 | 1.0 (3.0) | 0.8 | 1.1 | 1.5 | 0.1 |
| 50 MB .md | 163 | 251 | 2.5 (20.4) | 0.9 | 1.3 | 1.6 | 1.3 |
| 50 MB .txt | 163 | 196 | 1.1 (20.4) | 0.7 | 1.0 | 1.3 | 0.1 |
| 100 MB .md | 281 | 360 | 1.5 (23.4) | 0.8 | 1.3 | 1.5 | 0.1 |
| 100 MB .txt | 326 | 341 | 1.2 (24.4) | 0.7 | 1.1 | 1.3 | 0.1 |
| 10 KB Markdown, rich | 54 | 61.5, an older build | 5.5 (8.8) | 3.3 | 5.7 | not measured | 0.1 |
| 900 KB Markdown, rich | 96 | 146 | 7.1 (210.7) | not measured | 7.4 | 5.1 | 0.1 |
| 50-page .docx | 100 | 37 | 2.8 (7.6) | 2.2 | 2.6 | 1.5 | read-only |
| 500-page .docx | 267 | 210 | 4.7 (7.6) | 2.7 | 4.4 | 1.5 | read-only |

All times in ms. What they show:

- **Source and plain text: as fast as the Mac at every size.** Opening is the same or quicker, keys and scroll frames stay under 2.5 ms, and the worst key (about 20 ms at 50 and 100 MB) is ⌘A or ⌘↓ across the whole file. A typed character costs 0.1 to 1.3 ms. Row 7.9 holds on iPad.
- **Rich: close to the Mac.** Frames cost 5.5 to 7.4 ms against the Mac's 3.3 to 5.1, inside a 120 Hz frame. The whole-document text map lane G added for iOS (`ios_map`) costs 0.1 ms a typed character at 900 KB, so it needs no change. ⌘A on 900 KB drew one 210 ms frame. [ENG-9513](https://gocircular.dev/s/vgbdje6) brought it to 14 to 16 ms (see "Fixed since").
- **Word documents: fast at any length now.** The Word view used to clone the document and build every block of it on every frame (`markie-office-view`'s `render_sheet`). Lane M, [ENG-9512](https://gocircular.dev/s/tkjbjg6), builds only the blocks near the screen. A key now costs 2.8 ms at 50 pages and 4.7 ms at 500, against 63 and 672 ms from the old build. A scroll frame costs 2.6 and 4.4 ms; before, it cost 63 ms at 50 pages, and at 500 pages the swipes drew no frame at all. Opening takes 100 and 267 ms, down from 143 and 870. These two rows are medians of two runs of each build, run in turns under a load average of 15 to 64. The old build is `rust/ipad` at de1dd2c6, with the Word fidelity work (#211) in both. The Mac gains the same: its columns are from PERF.md's "Word documents" section, measured headless on the same code, with no window on screen. Its open time runs from reading the .docx to the view's first painted frame. One frame stays as slow as before: the first one after a zoom step, which lays out every block above the view again so the view lands on the same text. What it draws has not changed. Screenshots of the 50-page document, at the top and the middle at 100%, at two places at 125% and at the end at 75%, match the old build's pixel for pixel. So do the same five places in a report with a table and lists, and in a file of borders and shading. The test is `testMWordPixels`, run by `rust/scripts/ios-word-pixels.sh`; the `M-` shots in this folder are from it.

## Every row

Score words: **works** (as on the Mac), **fixed** (in this lane, works now), **gap**, **design** (not on iPad by design), **device** (needs a real iPad). Evidence names a UI test, a screenshot from this run (`h-` names are working shots, not committed; `H-` ones are in this folder), or the shared code.

### Section 7: Source mode

| # | Row | iPad | Evidence and notes |
|---|---|---|---|
| 7.0 | What the user can do (group) | works | Follows its children. The Mac's FAIL is 7.4, Kirby's choice; the iPad matches it |
| 7.1 | Source (⌘2), Split (⌘3), Rich (⌘1) | works | `testHSourceKeys`: ⌘2, ⌘3 and ⌘1 from a hardware key |
| 7.2 | Find and replace (⌘F, ⌥⌘F) | fixed | `testHSourceKeys` opens both. Return in the find field now reaches it (H5). Escape cannot be sent by XCUITest; the bar's × closes it |
| 7.3 | Format GFM tables (⌥⌘T) | works | `testHSourceKeys` |
| 7.4 | Syntax highlighting of fenced code | works | Same 36 grammars as the Mac; the fixture's Rust block is coloured. The Mac's FAIL (about 150 languages in Electron) is Kirby's choice |
| 7.5 | Undo and redo through the menu | fixed | ⌘Z in Source was gpui-base's Control set on iOS (H6). The iPad menu bar's Edit menu sends the same keys (lane A) |
| 7.6 | Large documents get a virtualized editor | works | The same 1 MB line and note. See "Large files" |
| 7.7 | CSV as a table, CSV ↔ GFM | works | `testHCsvWalk` |
| 7.8 | Files | works | Shared code |
| 7.9 | Performance on a 1 to 100 MB buffer | works | See "Large files" |
| 7.19 | ⌥↑ ⌥↓ move lines | works | `testHSourceKeys` |
| 7.20 | ⇧⌥↑ ⇧⌥↓ copy lines | works | `testHSourceKeys` |
| 7.21 | ⇧⌘K deletes lines | works | `testHSourceKeys` |
| 7.22 | ⌘D adds the next match | works | `testHSourceKeys` |
| 7.23 | ⇧⌘L selects every match | works | Same binding table and routing as ⌘D; not driven on its own |
| 7.24 | ⌥⌘G goes to a line | fixed | H5 |
| 7.25 | ⌘↵ inserts a blank line below | fixed | gpui-base read ⌘↵ as submit only on macOS (H6). Not driven: XCUITest's Return never arrives |
| 7.26 | ⌘[ ⌘] outdent and indent | works | Same binding table; not driven on its own |
| 7.27 | The rest of CodeMirror's basic setup | fixed | H6. See the key table below |
| 7.28 | ↵ continues Markdown markup | works | `testHSourceKeys`, `testH5ReturnInAField`: a new `- ` item. With the on-screen Return too, since H5 |
| 7.29 | ⌫ after markup removes one level | fixed | H7 for the on-screen ⌫. A hardware ⌫ already worked (idb) |
| 7.30 | A pasted URL over a selection makes a link | works | Shared code behind GPUI Kit's Paste action, which the edit menu's Paste sends (lane B) |

### CodeMirror's key table on iPad

Every key in [the Mac table](../AUDIT-EDITORS.md#codemirrors-basic-setup-against-markie-rs-source-2026-11-25) reaches Source the same way on iPad: a hardware key is a press GPUI sees first. Before H6, the gpui-base rows (arrows with ⌘ and ⌥, deletes, ⌘A, ⌘Z ⇧⌘Z, ⌘F) had the Control set on iPad. After it, they are the Mac's. Keys an iPad keyboard lacks (Home, End, Page Up and Down, F3) come from fn with the arrows, as on a Mac laptop. Markie's own rows (7.19 to 7.30) were always bound the same on both. The on-screen keyboard's Return, Tab and ⌫ are keys now too (H5, H7).

### Section 7a and 7b: the CSV table

| # | Row | iPad | Evidence and notes |
|---|---|---|---|
| 7.10 | Table / Text switch | works | `h-csv-1-open` |
| 7.11 | Saving keeps the file's form | works | Shared code (`csv_table::tests`) |
| 7.12 | Header row, row numbers, column widths, truncation | fixed | Column resize by finger (H4) |
| 7.13 | Sort and filter | works | The sort arrow always shows on iOS (lane F) |
| 7.14 | Arrows, editing keys, Tab | works | `testHCsvWalk`: arrows move, a typed key starts editing with the keyboard's ✓ key, ⌘Z undoes. A double tap edits by finger |
| 7.15 | Edit, add and delete rows and columns, undo | works | `testHCsvWalk`: + Row, ⌘Z |
| 7.16 | Copy and paste blocks | works | `testH4CsvColumnTakesAFinger` copies a cell with ⌘C and reads it from the pasteboard |
| 7.17 | 100,000 rows | works | Shared code; the Mac's numbers |
| 7.18 | With a real pointer, keyboard and clipboard | fixed | On iPad: a finger for selection and resize (H4), hardware keys, the clipboard. "Beside Electron's frame" is the Mac audit's open capture |
| 7b.1 to 7b.8 | The sheet look | works | `h-csv-*`: letters, numbers, name box and formula bar, the grid, the ring, the tab bar |

### Section 8: the rich editor

| # | Row | iPad | Evidence and notes |
|---|---|---|---|
| 8.0 | What the user can do (group) | device | Follows 8.6's last check |
| 8.1 | WYSIWYG blocks and sized pictures | fixed | `testHRichWalk`; picture resize by finger (H3) |
| 8.2 | Math | works | `h-rich-7-scrolled`: inline and block |
| 8.3 | Inline HTML marks | works | Shared code |
| 8.4 | Formatting rail and toolbars | works | `h-rich-5-bold`: the toolbar's B on a selected word, then ⌘Z |
| 8.5 | Section rail, lightbox, statistics | works | `h-rich-2-stats` (⇧⌘I) |
| 8.6 | Zoom, page width, pinch | device | ⌘= ⌘- ⌘0 and ⌥⌘] ⌥⌘[ in `testHRichWalk`. Pinch is fixed (H2) and pinching out zooms in on the simulator. Pinching in, and a real pinch's feel, need a device |
| 8.7 | Front matter held aside | works | Shared code |
| 8.8 | Byte-for-byte preservation | works | Shared code |
| 8.9, 8.10 | Files | works | Shared code |
| 8.11 | Compatibility (group) | works | |
| 8.12 | Yjs names | works | Shared code. Live Docs is hidden on iPad (lane E); Cloud rooms use the same names |
| 8.13 | tiptap-markdown rewrites | works | Shared code, the Mac's IMPROVEMENT |
| 8.14 | `$…$` kept as written | works | Shared code |
| 8.15 | `<img width>` | fixed | H3 writes it by finger |
| 8.16 to 8.20 | Rust port notes | works | Shared code. A video card's web view is lane J's |

### Section 9: saving

| # | Row | iPad | Evidence and notes |
|---|---|---|---|
| 9.0 | What the user can do (group) | works | |
| 9.1 | Autosave | works | `testHSaveWalk`: the typing is on disk within 3 s |
| 9.2 | Crash draft strip | works | The run before H1 showed it: "Markie recovered unsaved changes from moments ago", with Restore and Discard |
| 9.3 | Outside change strip, conflict | works | `testHSaveWalk`: "editors.md changed on disk", Reload |
| 9.4 | Closing flushes pending saves | fixed | H1 |
| 9.5 | Files | works | Shared code |
| 9.6 to 9.9 | Compatibility | works | Shared code |

### Section 13: History

| # | Row | iPad | Evidence and notes |
|---|---|---|---|
| 13.0 to 13.9 | History | works | `h-rich-9-history` (⌥⌘Y): the full page, the versions with authors, outside edits as their own rows, Highlight changes. Shared code for retention and storage |

### Section 24: link previews

| # | Row | iPad | Evidence and notes |
|---|---|---|---|
| 24.1 | Hover card | gap | No pointer hover on iPad yet (see "Gaps left"). A finger never hovers, and the Mac has no touch screen, so the card is owed only to a trackpad or mouse |
| 24.2 to 24.4 | Files, the card's data, limits | works | Shared code |

## The leftovers named in the task

- Picture corners and CSV columns now take a finger (H3, H4).
- Spell check marks show in every paragraph: both misspellings in the fixture's two paragraphs get Markie's red dotted underline in View and in Source, as on the Mac (`h-rich-1-open`). UIKit adds no second set.
- Dragging a picture out is not built on the Mac either, so the iPad matches.

## Fixed since

Both were found by lane H and left open, then fixed in [ENG-9513](https://gocircular.dev/s/vgbdje6).

- Typing right after a tap could split. In `testHSaveWalk`, the first letter typed after an outside change landed at the paragraph's end and the rest at the end of the title. It was not the test. UIKit's text gestures held back the finger's lift while they could still recognize a double tap or a tap and drag, up to about 0.3 s. GPUI makes its tap, and moves the caret, only on that lift, so a key typed inside the wait went to the old caret. The "changed on disk" strip moved the page during the wait, so the tap then landed on the title. Now a typed key or text first hands GPUI the end of a tap UIKit still holds, if the finger has lifted (`gpui_ios`'s `release_lifted_tap`). UIKit's hold stays otherwise, because it is what delivers a double tap to GPUI as one burst. Releasing every lift at once was tried first and broke lane G's double tap in 4 of 6 runs. The Mac gets clicks straight from AppKit, so it cannot hit this.

  `testNTypeAfterOutsideChange` repeats the walk at seven waits around the 1 s disk poll and checks " Mine." lands whole, in one place. Before the fix, 2 of 7 rounds split it. After, 14 of 14 rounds over two runs were whole, and the trace shows the held tap released in 13 of them. Lane G's `SelectionGTests`, G6's double and triple tap included, lane C's selection tests and this lane's tests pass on the same build.

- ⌘A in a 900 KB rich document drew one 210 ms frame on iPad. The fix is in shared code, so the Mac is fixed too. The cost was not the selection's drawing. The toolbar and the format rail read the selection's marks (bold, link and the rest) about seven times a frame, and each read copied every character of the document with its marks, about 100 ms a read. They now read the marks in place, in one pass that stops once the answer is settled (`markie-rich`'s `selection_marks`).

  | ⌘A frame, 900 KB rich | Before | After |
  |---|---|---|
  | iPad simulator, debug build (`ios-perf-large.sh`) | 402 ms | 14.1 and 16.4 ms |
  | Mac, debug build (hidden-window scene bench) | 275 ms | 25 to 31 ms, as a plain frame |
  | Mac, release build (hidden-window scene bench) | 148 to 155 ms | 20.5 to 21.7 ms, as a plain frame |

  Lane H measured 210 ms on a lighter-loaded machine; the before and after above were taken back to back on the same one. Every frame with the whole document selected cost as much as the ⌘A frame before the fix, so scrolling a full selection was slow too; it now costs a plain frame.

## How to run it

Lane H's tests also run with every other lane's in one go, `scripts/ios-uitest-all.sh <out-dir>`, which seeds the editors fixtures too. The two probes and the perf test run only from the commands below. The whole suite's run counts and times are in `docs/rust-port/IPAD-SPIKE.md`, under "Testing".

```sh
cd rust
MARKIE_SIM_DEVICE="Markie iPad H" scripts/ios-sim.sh build
xcrun simctl install <udid> target/ipad-spike/MarkieRS.app
MARKIE_SIM_DEVICE="Markie iPad H" scripts/ios-uitest-all.sh <out-dir>               # every lane's tests, H1 to H7 among them
MARKIE_SIM_DEVICE="Markie iPad H" scripts/ios-uitest-editors.sh <out-dir>            # H1 to H7
MARKIE_SIM_DEVICE="Markie iPad H" scripts/ios-uitest-editors.sh <out-dir> testHSourceKeys testHRichWalk testHCsvWalk testHSaveWalk
MARKIE_SIM_DEVICE="Markie iPad H" scripts/ios-uitest-editors.sh <out-dir> testNTypeAfterOutsideChange   # ENG-9513, about 4 min
MARKIE_SIM_DEVICE="Markie iPad H" scripts/ios-perf-large.sh <out-dir> <fixtures...>
```

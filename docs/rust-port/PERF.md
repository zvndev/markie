# Markie RS performance

Date: 2026-11-22. Goal set by Kirby on 2026-11-21: Markie RS must be much faster than Electron Markie (0.9.7). "Much faster" means at least 2x on launch and open, and no worse anywhere.

## Word documents (ENG-9512)

Date: 2026-12-15, updated 2026-12-16 after review of #212, branch `rs/word-view-speed`. The Word view used to clone the document and build every block of it on every frame, so a frame cost grew with the document. It now builds only the blocks near the screen.

### Summary

- **A scroll frame costs 1.2 to 1.5 ms at 50 pages and at 500**, in a Mac window and in an iPad-sized one. Before, it cost 42 ms at 50 pages and 460 ms at 500 in the Mac window.
- **A key costs 2 to 3 ms**, down from 82 ms at 50 pages and 957 ms at 500.
- **Opening is faster**: 44 ms instead of 112 ms at 50 pages, and 331 ms instead of 1,261 ms at 500. Most of what is left is reading the .docx.
- **A typed character costs 18.6 ms at 50 pages and 181 ms at 500**, over the 16 ms budget at both lengths. The view's part is small: 0.4 and 4.3 ms to rebuild its list of blocks, and a frame of 1.5 to 2 ms. The rest is the edit itself in `markie-office`, whose `replace_docx_text` parses all of document.xml again on every edit. That is outside the view and is left for a decision. Before, the frame after an edit cost what any frame did, 42 and 457 ms.
- **What stays as slow as before**: the first frame after a zoom step, a switch between Page and Continuous view, a change of paper, orientation or margins, or a change in the width of the Continuous column. A zoom step in Page view, or in a column held at its 960 px cap, lays out every block above the view again so the view lands on the same text. At the end of the 500-page document that one frame costs 371 to 462 ms, about what every frame cost before. The frame after it costs 34 to 56 ms, then 2 to 8 ms.
- The other changes lay out every block once, wherever the view is, because a block's old height says little about its new one. That frame lays out as much as a zoom step at the end of the document and costs about as much, at the start of the document too, where a zoom step is cheap. The frame after it is back to 2 to 3 ms. Opening a panel beside a column held at its cap lays out nothing again. RTF and ODT files open in Continuous view: in a window narrower than about 1,030 px the column narrows as the scrollbar appears, so opening one pays that frame once. At 40 pages that frame lays out 327 of 327 blocks in a 1,000 px window, against 19 at 1,180 px.
- **What is new**: after opening, the view measures the rest of the document 48 blocks a frame, at 5 to 6 ms a frame. That takes 11 frames at 50 pages and 88 at 500, about 1.5 s. The view holds still meanwhile, but the scrollbar's thumb settles as estimates become heights.

### Results

Medians of 3 runs of the old view and 4 of the new, run in turns. All times are ms. The Mac window is 1440 by 900; the iPad-sized one is 1180 by 820, the parity audit's simulator window. A scroll frame is one of 180 frames in three fast swipes. A key is testHPerf's: ⇧↓ ten times, ⌘A, ←, ⌘↓, each with the frame it paints.

| Window | Document | Open: before | After | Scroll frame: before | After | Key: before | After |
|---|---|---|---|---|---|---|---|
| Mac | 50 pages | 112 | 44 | 42.2 | 1.45 | 82.0 | 2.50 |
| Mac | 500 pages | 1,261 | 331 | 457 | 1.36 | 957 | 3.09 |
| iPad-sized | 50 pages | 281 | 76 | 92.7 | 1.20 | 149 | 2.23 |
| iPad-sized | 500 pages | 4,132 | 323 | 468 | 1.31 | 899 | 2.61 |

The iPad-sized "before" medians run high: one of their three runs started under a load average of 141 and ended under 801. In the Mac rows, the runs' scroll frames agree within 3% and their keys within 27%.

Re-measured after taking in the Word fidelity work (#210), at 27cae120: medians of four runs of the new view, under a load average of 180 to 620. The fixture carries few Word looks, so this shows the merge cost the sheet nothing, not what a heavily styled file costs.

| Window | Document | Open | Scroll frame | Key |
|---|---|---|---|---|
| Mac | 50 pages | 37 | 1.53 | 2.20 |
| Mac | 500 pages | 210 | 1.54 | 2.66 |
| iPad-sized | 50 pages | 54 | 1.48 | 2.27 |
| iPad-sized | 500 pages | 247 | 1.33 | 1.87 |

The zoom step, from its own test (`zoom_cost`): five steps at the end of the 500-page document, iPad-sized window, in the quietest run of each.

| | First frame after the step | The next frame | The one after |
|---|---|---|---|
| Before | 412 to 533 | 366 to 468 | 375 to 442 |
| After | 371 to 462 | 34 to 56 | 1.5 to 8.0 |

Under heavier load, single first frames after a zoom reached 1.2 to 3.4 s in the new view. The new view's runs are short, so one load spike moves them more.

The changes that lay out every block, from `zoom_cost` at 500 pages in the iPad-sized window, with the zoom steps of the same run for scale. This run was under a load average of 700 to 990, so every number is several times a calm run's: compare the rows, not the values. The test app draws the frame after a mode switch or a panel change inside the update that makes it, so each change is timed by the clock, from the update to the end of the first frame `draw` runs. A zoom step's heavy frame is the one `draw` times, so the zoom table above stands.

| Change | Blocks laid out, of 4,099 | First frame | The next frame |
|---|---|---|---|
| A zoom step at the end | 3,257 to 4,099 | 2,800 to 3,869 | 180 to 348 |
| Page to Continuous, or back, at the end | 4,099 | 4,102 to 4,429 | 2.3 |
| Page to Continuous, or back, at the start | 4,099 | 3,558 to 4,060 | 1.7 to 2.8 |
| The tool panel opened or closed beside a column below its cap, at the start | 4,099 | 3,919 to 4,278 | 2.4 to 2.7 |

A typed character, from its own test (`type_cost`): 17 characters typed one at a time into the middle of an editable document of the same shape, made in code with `create_rich_document`, in the Mac window. Medians under a load average of about 60.

| Document | A typed character, with its frame | The edit in `markie-office` | Rebuilding the view's list of blocks |
|---|---|---|---|
| 50 pages | 18.6 | 17.0 | 0.39 |
| 500 pages | 181 | 179 | 4.25 |

The review fixes cost scrolling and keys nothing visible. In two runs of the fixed view under a load average of 800 to 960, scroll frames took 1.7 to 2.1 ms and keys 2.2 to 5.6 ms, against 1.6 to 3.3 and 2.3 to 14.5 ms for four runs of the view before the fixes under 215 to 350.

In those two runs, the typing test gave 44 and 51 ms at 50 pages and 264 and 499 ms at 500. The edit was all but 0.4 ms of it at 50 pages, and all but 4 to 11 ms at 500.

### What changed

| Change | Where | Effect |
|---|---|---|
| The view lends the document to each block instead of cloning it every frame | `view.rs` `render_sheet` | One copy of the document a frame fewer |
| Only blocks on screen, half a screen either way, the caret's and the selection anchor's are built. The rest are spacers as tall as the blocks were when last drawn | `sheet.rs` `plan`, `view.rs` | A frame builds about one screen, at any length |
| Each drawn block reports its laid-out height. A height holds until the block's content, the zoom, the view mode, the page's width and side margins, or the sheet's width changes. A block's content is fingerprinted from its text, runs, style, spacing, list, pictures and page breaks, and from the Word looks it carries whole (borders, shading, indents, tab stops, line rules, run effects, a table's grid) | `sheet.rs` `hash_paragraph`, `view.rs` `rebuild_sheet` | Spacers are exact, so every block sits where it did |
| Blocks not measured yet count as an estimate from their text, on the device-pixel grid as laid-out heights are. 48 a frame are laid out hidden, out of the flow; the next frame moves the scroll by what they changed above the view | `sheet.rs` `settled_shift` | The view holds still while the document is measured, to the device pixel |
| A paragraph's lookup by id uses a map rebuilt once per document version. It was a search through every paragraph, for every block, so a frame grew with the square of the document | `editor.rs` `paragraph_index` | |
| Page-break hints are found in one pass a document version, not per block | `layout.rs` `break_hints` | |
| A paragraph drawn again with the same text, runs and width keeps last frame's lines | `flow.rs` `FlowText::keep` | Scrolling shapes only what comes into view |
| Pictures are decoded once a document version | `view.rs` `refresh_images` | |
| A frame about to reveal a far caret (⌘↓, an Outline heading, a Find match) lays out a screen either way of it. The reveal checks that the screen it shows was laid out; if estimates left part of it out, it lays out twice as far and reveals on the next frame. The frame after a reveal holds the caret's block still, and any other frame finds the view's top in last frame's layout | `sheet.rs` `plan_from`, `anchor_at`; `view.rs` the reveal | A far jump lands where drawing every block does, even before the document is measured |
| A mode switch, a paper or margin change, a change in the column's width and a zoom in a column below its cap lay out every block once. A block laid out at a width the frame did not plan for asks for another frame | `view.rs` `plan_sheet`, `room` | These land where drawing every block does, on their first frame |

What keeps the view the same:

- `sheet_tests.rs` draws the same document twice, once building every block as before. At zooms 1, 1.25 and 0.75, in Page and Continuous view, scrolled to five places, every paragraph on screen is painted at the same pixels, the sheet is as tall, and clicks at four points find the same text.
- The same check over the Word fidelity corpus's 24 files (borders and shading, tab stops, Word tables, numbering, pictures, text boxes), zoomed in a short window so most of each file is spacers.
- Arrow keys through several screens, ⌘↓ and ⌘↑, and arrows up from the end move the caret and the view as before.
- An edit far above the view moves the view as before, on the very next frame.
- A zoom step or a view switch mid-document lands on the same text, at the same offset, on the very next frame. Without the relayout above the view, it landed 4.4 px off.
- A jump into blocks not measured yet holds still while they are measured.
- A far jump before the document is measured (⌘↓ to the end, an Outline heading in the middle, ⌘↑ to the start) lands where drawing every block does, in Page and Continuous view. Before a fix found in review of #212, ⌘↓ in the first frames after opening left the caret 91 px off.
- A change of paper or orientation mid-document, before it is measured, lands where drawing every block does on its first frame. Before the same review's fix, Landscape left the caret 1,280 px off screen until the next input.
- Opening and closing the tool panel or the outline beside the Continuous column lands where drawing every block does. Beside a column held at its 960 px cap, nothing is laid out again.
- Print and PDF export never read the view; they lay out the document themselves (`markie_export::office_pdf`).

### How it was measured

Headless, with no window on screen: GPUI's test platform with the Mac's real CoreText text system, in a release build (`frame_tests.rs`). The old view was built from 1e650780 with only the test module added. The fixture is `scripts/bench/gen-fixtures.py`'s .docx, made in code at any length: per page a heading, six paragraphs of four sentences, a 4 by 3 table on every fifth page and a hard page break. The Mac's load average was 72 to 860 on 18 cores during the runs, from other agents' builds and simulators.

```sh
cd rust
cargo test -p markie-office-view --release --lib frame_cost -- --ignored --nocapture
cargo test -p markie-office-view --release --lib zoom_cost -- --ignored --nocapture
cargo test -p markie-office-view --release --lib type_cost -- --ignored --nocapture
```

### Real pages in Page view (ENG-9525)

Date: 2026-12-16, branch `rs/word-pages`. Page view now draws real pages (see [WORD-FIDELITY.md](WORD-FIDELITY.md#lane-p-pages-eng-9525)): pagination runs over every block whenever a height changes, and each page near the view is built with its slices of blocks, header and footer. The benchmarks above are unchanged and open Word files in Page view, so they time the new pages.

- **A scroll frame costs 0.7 to 0.8 ms** at 50 and 500 pages, in both windows. Continuous view, on the same branch under the same load, cost 1.4 to 2.4 ms.
- **A key costs 1.3 to 1.7 ms.** Opening the 500-page file costs 168 to 179 ms; the view then measures the rest 48 blocks a frame, at about 4 ms a frame, over 87 frames.
- **A zoom step at the end of the 500-page file** still lays out every block in one frame, 271 to 437 ms. The frame after it now costs 2 to 4 ms, not 34 to 56: the pages are exact after that one frame.
- **A switch to Page view** lays out the blocks above the view in its first frame and paginates the rest as they are measured: 16 ms at the start of the file, 280 to 305 ms at the end.
- **A typed character** costs 12.7 to 13.2 ms at 50 pages and 114 to 125 ms at 500. The edit in `markie-office`, as the test times it, is all but 0.9 to 1.4 ms of it at either length.

Medians of three runs, under a load average of 10 to 18, so lower than the tables above, which ran under 60 to 960. All times are ms.

| Window | Document | Open | Scroll frame | Key | First frame after a zoom step |
|---|---|---|---|---|---|
| Mac | 50 pages | 27 | 0.78 | 1.62 | 34 |
| Mac | 500 pages | 169 | 0.80 | 1.53 | 351 |
| iPad-sized | 50 pages | 37 | 0.72 | 1.32 | 41 |
| iPad-sized | 500 pages | 179 | 0.77 | 1.65 | 406 |

After merging lane Q's floating objects (#217), three more runs under a load average of 11 to 15 gave scroll frames of 0.84 to 1.26 ms and keys of 1.6 to 2.4 ms. The fixture has no objects, so the difference from the table is the merged code's per-frame checks, or load. After merging lane R's text work (#214) as well, three runs under a load average of 15 to 20 gave scroll frames of 0.76 to 1.41 ms, keys of 1.4 to 3.1 ms, and first frames after a zoom step of 361 to 469 ms at 500 pages.

Setting footnotes at the foot of their page (P7) costs nothing measurable. The builds before and after it were run in turn, three times each, under a load average of 330 to 480 from other builds: both gave scroll frames of 0.83 to 1.9 ms and first frames after a zoom step of 420 to 1,800 ms at 500 pages, the spread coming from the load. At 500 pages the best scroll frames were 0.83 ms before and 0.93 ms after in the Mac window, and 1.16 ms before and 0.90 ms after in the iPad-sized one: neither build is ahead.

After the review fixes on #221, one run under a load average of 7 gave scroll frames of 0.92 to 1.15 ms, keys of 1.5 to 2.7 ms and first frames after a zoom step of 420 to 425 ms at 500 pages, in line with the runs above.

A long table split across pages used to cost a frame per page it reached. Each built page laid out the whole table and clipped it to its slice, and a caret in the table built every page the table reached. The new benchmark `long_table_cost` opens a table of 1200 rows of 8 one-line cells, 49 pages, in Page view, with the caret in it. Each built page now lays out only the rows its slice shows, and only the page that shows the caret's line is built with the pages near the view. Release build, under a load average of 6 to 9:

| Long table, iPad-sized window | Before | After |
|---|---|---|
| Frame at the top, caret in the first row | 5,365 ms, 470,401 text layouts | 14.1 ms, 400 text layouts |
| Frame at the top, caret in row 600 | 5,449 ms, 470,401 text layouts | 19.6 ms, 600 text layouts |
| Scroll frame in the middle | 5,430 ms | 21.7 ms |

Before is the same tree with fix 5 switched off, three frames each; after is 20 frames each and 60 scroll frames. What a frame still costs is the cells on screen: about 0.035 ms a text layout. A table is measured once, by one copy that lays out every row, and again only when its content or the look changes.

The first build of real pages cost 5 to 7 ms a scroll frame, at 50 pages as at 500. The row that holds a page's columns had no set minimum width, so taffy asked every paragraph on a built page for its narrowest width, and `FlowText` laid each one out unwrapped and then wrapped again, every frame: about 120 layouts a frame where Continuous view does 16. Each column's minimum width is now its width (`view_page.rs` `page_element`). A run of pages off the view is one spacer, so a frame lays out a few elements however long the document is.

### Word typing speed (ENG-9540)

Date: 2026-12-16, branch `rs/word-typing`. Typing in a large Word file used to re-parse all of `word/document.xml` and rebuild the full document model in `replace_docx_text` on every character, clone the full document into the undo stack, re-hash all 3,500 blocks in `WordView::rebuild_sheet`, and scan all paragraphs for toolbar fonts and status bar word counts.

`markie-office` now indexes editable run text spans and defers XML patching until save (`export_docx`) or a structural edit (`replace_docx_range`, `apply_docx_operations`). `DocxDocument::replace_text_in_place` and `restore_text_in_place` update only the touched paragraphs and runs while keeping untouched paragraphs and ZIP parts byte-identical. `WordEditor` stores inverse text deltas in undo/redo history, keys its paragraph lookup map on structural changes, and updates word count and UTF-16 length incrementally. `WordView` re-hashes only the blocks touched by typing (`try_update_sheet_blocks`) and builds the toolbar font picker list lazily on click.

Medians of three paired release runs of `type_cost` (17 typed characters in the middle of the document, plus 5 undos and a full `.docx` export), on `origin/rust/markie-rs` (`e367090c`, Before) and `rs/word-typing` (After), under a load average of 14 to 18. All times are ms.

| Window | Document | Typed character: before | After | Engine edit: before | After | Undo: before | After | Export: before | After |
|---|---|---|---|---|---|---|---|---|---|
| Mac 1440x900 | 50 pages | 13.12 | 2.52 | 10.17 | 0.01 | 2.70 | 2.51 | 9.3 | 9.9 |
| Mac 1440x900 | 500 pages | 119.72 | 2.51 | 112.08 | 0.04 | 7.55 | 2.30 | 106.3 | 102.9 |
| iPad-sized 1180x820 | 50 pages | 13.03 | 2.22 | 10.16 | 0.01 | 2.62 | 2.30 | 9.7 | 9.5 |
| iPad-sized 1180x820 | 500 pages | 115.85 | 2.26 | 108.65 | 0.04 | 7.90 | 2.48 | 98.3 | 105.9 |

- **A typed character in the 500-page file drops from 119.7 ms (181 ms in the earlier ENG-9512 run) to 2.51 ms on the Mac**, and from 115.9 ms to 2.26 ms in the iPad-sized window, well under the 16 ms frame budget.
- **Typing cost is flat from 50 to 500 pages**: 2.52 ms vs 2.51 ms on Mac, and 2.22 ms vs 2.26 ms in the iPad-sized window. The engine edit itself drops from 112.1 ms to 0.04 ms at 500 pages.
- **Undo at 500 pages drops from 7.6 to 2.3 ms** and avoids cloning the full document on every keystroke.
- **Export stays at ~100 ms at 500 pages** (including full re-read validation via `open_docx`), and `frame_cost` stays unchanged (scroll frames 0.74 to 0.82 ms, keys 1.32 to 1.70 ms, 500-page open 150 to 151 ms).

### Word Enter, Backspace, Delete and Word-saved files (ENG-9548)

Date: 2026-12-16, branch `rs/word-enter-undo`. After ENG-9540 made single-paragraph typing fast, edits that changed paragraph structure — Enter (mid-paragraph or at end), Backspace at a paragraph's start, Delete at a paragraph's end, and cross-paragraph selection deletes — still fell back to `replace_rich_range`, which reparsed `word/document.xml`, rebuilt the full document model (~230 to 250 ms at 500 pages), pushed a whole-document `Snapshot` into undo history, and bumped `structure_generation` so `WordView::rebuild_sheet` re-hashed all ~3,500 blocks (~15 to 21 ms). In addition, the first keystroke in each paragraph of a Word-saved file carrying `w:proofErr` or `w:lastRenderedPageBreak` markers bypassed the in-place typing path because `WordEditor` refused in-place edits that invalidated derived markers.

`markie-office` now implements incremental structural range edits (`DocxDocument::replace_range_in_place` and `restore_range_in_place` in `docx/incremental.rs`) and single-paragraph formatting edits (`DocxDocument::apply_format_in_place` for `FormatRun`, `FormatRange`, and `FormatParagraph`) that materialize and patch only the touched `<w:p>` byte spans in place, re-resolve run and paragraph styles via cached `StyleResolver` / `ListDisplay` / table-cell layers, defer full XML assembly until save or non-incremental operations, and emit compact reversible `DocxRangeDelta`s instead of cloning the document. In-place typing now also handles derived-marker invalidation (`newly_invalidated` / `restore_text_patch_in_place`) so the first key in every Word-saved paragraph stays on the fast path while full undo restores exact original bytes. `WordEditor` updates `ParagraphIndex` and stats incrementally, deduplicates `Arc`-shared backing buffers in snapshot history accounting, and logs `IncrementalEdit::ParagraphSplice` alongside `IncrementalEdit::Text`, while `WordView::try_update_sheet_blocks` splices `blocks`, `slots`, `hints`, `collapse` and `block_of` in place without rebuilding the sheet.

Extended release benchmark `type_cost` at 500 pages (`scripts/bench/gen-fixtures.py` shape: Heading1, 6 body paragraphs, grid-less 4×3 table every 5th page, hard page breaks; plus a Word-saved variant with `w:proofErr` and `w:lastRenderedPageBreak` markers). Before is a baseline run on `origin/rust/markie-rs` (`dcffa2d9`, load average ~117); After is the median of 3 runs on `rs/word-enter-undo` (load average 9 to 11). All times are ms (engine median in parentheses).

| Edit (500 pages) | Mac 1440×900: before | After | iPad 1180×820: before | After |
|---|---|---|---|---|
| Typed char | 3.05 (0.06) | 1.61 (0.03) | 2.42 (0.06) | 1.37 (0.03) |
| Plain backspace (in-para) | 2.68 (0.06) | 1.68 (0.03) | 2.90 (0.06) | 1.35 (0.03) |
| Enter mid-paragraph | 251.38 (230.33) | 1.87 (0.15) | 264.08 (243.97) | 1.69 (0.13) |
| Enter at paragraph end | 266.17 (249.10) | 2.09 (0.13) | 253.96 (242.14) | 1.93 (0.12) |
| Backspace at paragraph start | 248.64 (234.35) | 1.99 (0.11) | 254.58 (232.21) | 2.00 (0.12) |
| Delete at paragraph end | 241.82 (225.39) | 2.11 (0.11) | 249.72 (234.25) | 2.07 (0.12) |
| Delete selection (in-para) | 3.21 (0.07) | 1.42 (0.03) | 2.56 (0.07) | 1.33 (0.03) |
| Delete selection (cross-para) | 255.06 (241.73) | 1.49 (0.12) | 243.26 (231.61) | 1.53 (0.13) |
| Paste one line | 2.70 (0.07) | 1.23 (0.04) | 2.91 (0.07) | 1.22 (0.04) |
| First key in Word-saved file | 23.65 (4.51) | 1.73 (0.05) | 26.36 (4.86) | 1.57 (0.04) |
| Undo (mixed structural + text) | 4.69 (worst 25.55) | 1.56 (worst 1.88) | 3.32 (worst 24.18) | 1.55 (worst 1.91) |

- **Every tested edit at 500 pages is now 1.2 to 2.1 ms** (worst case 1.3 to 2.3 ms) on both Mac and iPad-sized windows, well under the 16 ms frame budget. Even discounting the load-average difference between baseline and after runs, structural edits dropped from ~85 to 110× the cost of typing to ~1.1 to 1.5×, with engine work dropping from ~230 to 250 ms to 0.11 to 0.15 ms.
- **First key in Word-saved paragraphs** drops from 23.7 to 26.4 ms (~8 to 11× typing) to 1.57 to 1.73 ms (same as ordinary typing).
- **`frame_cost` stays unchanged**: 500-page open 146.5 to 149.8 ms, scroll frame 0.73 to 0.92 ms, key 1.39 to 1.44 ms. Export at 500 pages is 134 to 141 ms.
- **Correctness**: `docx_incremental_differential.rs` runs 108 random sequences across 6 synthetic fixtures plus a permanent non-ignored real-corpus pass over all 36 editable `word-fidelity` and `markie-export` golden `.docx` files (432 release sequences: 3,398 fast text edits, 2,068 fast structural edits, 1,148 fast format edits, 2,106 undos, 995 redos plus full unwind) against full `replace_docx_range`/`replace_docx_text`/`apply_docx_operations` rebuilds, verifying identical models (including run `resolved_style` and `display`), reopened exports, untouched-paragraph and ZIP-part byte identity, list-numbering restarts, and exact original bytes on unwind. `sheet_tests.rs` verifies incremental structural and formatting splices match drawing every block pixel for pixel in Page and Continuous view.

## Large documents (editors 7.9)

Date: 2026-11-28, branch `t3/markie-rs-large-file-speed` (from `t3/markie-rs-perf-79`), against Electron Markie 0.9.7 (main e8440384 on Electron 42.11.18). Three runs of each, medians. The first timed run, on branch `t3/markie-rs-perf-79` before these fixes, is the "Before" column.

### Summary

- **Markie RS is now faster than Electron at every size, in both .md and .txt, on open and on save.** It also keeps its lead in typing, scrolling and memory.
- **Open**: 100 MB is editable in 341 to 360 ms, against Electron's 640 ms (text) and 1,418 ms (Markdown). Before the fixes it took 1.9 s.
- **Save**: 100 MB saves in 87 to 114 ms, against Electron's 479 to 557 ms. Before the fixes it took 0.8 to 0.9 s. The main thread is held for 1 to 3 ms of it.
- **Verdict for 7.9: PASS.** Every row is equal or better.
- A file of exactly 100,000,000 bytes is refused by both apps before it is read (`MAX_DOC_BYTES`), so "100 MB" here is 99,999,000 bytes.

| Fixture | Editable: Electron | Before | After | Save: Electron | Before | After |
|---|---|---|---|---|---|---|
| 1 MB .md | 304 | 101 | 78.7 | 27.0 | 24.2 | 16.6 |
| 1 MB .txt | 276 | 80.4 | 50.8 | 23.0 | 20.0 | 15.8 |
| 10 MB .md | 406 | 254 | 98.9 | 74.0 | 99.7 | 22.2 |
| 10 MB .txt | 283 | 210 | 98.5 | 73.0 | 101 | 42.5 |
| 50 MB .md | 999 | 952 | 251 | 245 | 466 | 55.0 |
| 50 MB .txt | 467 | 995 | 196 | 291 | 459 | 52.6 |
| 100 MB .md | 1,418 | 1,905 | 360 | 557 | 940 | 114 |
| 100 MB .txt | 640 | 1,895 | 341 | 479 | 806 | 87.0 |

Editable and save are in ms. Electron's columns are from this run, taking turns with the "After" build; "Before" is Markie RS in the first run. Markie RS is 1.9x (100 MB .txt) to 5.4x (1 MB .txt) faster to open, and 1.5x (1 MB .txt) to 5.5x (50 and 100 MB .txt) faster to save.

### Results

Medians of 3 runs. Load is the 1-minute load average when the run started, on 18 cores. "Save, main thread" is how long ⌘S held Markie RS's main thread; the save column is the whole save, until it has landed and been recorded.

| Fixture | App | First paint ms | Editable ms | Peak RSS MB | Scroll frame ms (median / p95 / max) | Key at start ms | Key at end ms | Save ms | Save, main thread ms | Load |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 MB .md | Electron | 284 | 304 | 1,207 | 3.1 / 3.9 / 4.5 | 6.6 | 26.7 | 27.0 | n/a | 530 |
| 1 MB .md | Markie RS | 76.2 | 78.7 | 282 | 1.4 / 1.8 / 3.8 | 1.0 | 1.1 | 16.6 | 1.6 | 436 |
| 1 MB .txt | Electron | 262 | 276 | 1,016 | 2.6 / 3.1 / 3.5 | 5.1 | 4.9 | 23.0 | n/a | 465 |
| 1 MB .txt | Markie RS | 48.9 | 50.8 | 161 | 1.2 / 1.5 / 3.9 | 0.7 | 0.7 | 15.8 | 1.1 | 496 |
| 10 MB .md | Electron | 348 | 406 | 1,556 | 4.2 / 5.3 / 16.7 | 15.1 | 34.8 | 74.0 | n/a | 397 |
| 10 MB .md | Markie RS | 96.4 | 98.9 | 807 | 1.6 / 1.9 / 4.3 | 0.9 | 0.9 | 22.2 | 2.8 | 368 |
| 10 MB .txt | Electron | 254 | 283 | 1,177 | 4.4 / 5.6 / 10.9 | 17.2 | 16.1 | 73.0 | n/a | 296 |
| 10 MB .txt | Markie RS | 95.4 | 98.5 | 293 | 1.5 / 1.7 / 4.2 | 0.8 | 0.8 | 42.5 | 1.2 | 277 |
| 50 MB .md | Electron | 879 | 999 | 2,543 | 7.0 / 14.5 / 25.6 | 67.8 | 83.1 | 245 | n/a | 249 |
| 50 MB .md | Markie RS | 248 | 251 | 1,989 | 1.6 / 1.9 / 4.2 | 0.9 | 1.0 | 55.0 | 1.6 | 231 |
| 50 MB .txt | Electron | 374 | 467 | 2,511 | 12.3 / 21.0 / 30.3 | 66.2 | 64.6 | 291 | n/a | 219 |
| 50 MB .txt | Markie RS | 194 | 196 | 855 | 1.3 / 1.6 / 3.8 | 0.7 | 0.7 | 52.6 | 1.0 | 410 |
| 100 MB .md | Electron | 1,239 | 1,418 | 4,190 | 20.1 / 35.5 / 50.5 | 116 | 138 | 557 | n/a | 388 |
| 100 MB .md | Markie RS | 357 | 360 | 2,607 | 1.5 / 1.8 / 4.1 | 0.8 | 0.9 | 114 | 1.5 | 408 |
| 100 MB .txt | Electron | 491 | 640 | 4,047 | 20.8 / 35.4 / 48.3 | 138 | 130 | 479 | n/a | 264 |
| 100 MB .txt | Markie RS | 339 | 341 | 1,556 | 1.3 / 1.6 / 3.3 | 0.7 | 0.7 | 87.0 | 1.2 | 261 |

The peak RSS of 1 MB .md in Markie RS is the median of two runs: on its first run the sampler read 0 twice, once in the full run and once when that sample was run again (`ps` failing under a load of 340 to 570).

### What changed

Profiled at 100 MB with samply on the scene bench. Before, opening spent about 1.05 s counting words and the outline and about 1 s on the editor's first frame; saving spent most of its time in SHA-256 and in copies of the text, all on the main thread.

| Change | Where | Effect at 100 MB |
|---|---|---|
| Word counts and the outline of a document in the large tier (1 MB and up) are counted on a background thread and land a moment after the text shows. Smaller documents count as before | `workspace.rs` `update_stats` | About 1 s off the open, and off every pause in typing |
| Without soft wrap, gpui-base finds the editor's rows in one pass over the rope's chunks instead of one rope seek per line (1.6 million lines) | `rust/vendor/gpui-base`, patched copy of 0.10.0 (`rust/vendor/README.md`) | About 1 s off the first frame |
| A large document in Source saves on its own thread. The main thread checks for an outside edit and clones the rope; the thread copies the text once, keeps the History version, writes and hashes, the last three side by side | `workspace/save_job.rs`, `markie_core::document::write_text_document` and `TextWrite` | ⌘S holds the main thread for 1 to 3 ms |
| SHA-256 uses the ARMv8 instructions (sha2 0.11 instead of 0.10, which ran in software here at about 160 MB/s) | `markie-core/Cargo.toml` | History's two hashes of a save, under the same load: about 1.4 s to about 0.25 s |
| History skips reading its newest version when its length differs from the file's | `markie-core/src/history.rs` | A 100 MB read and hash saved on most saves |
| Opening remembers the file's size and modified time from before the read, so the first save does not read the file back to check for an outside edit | `markie-core/src/disk.rs` `remember_read` | A 100 MB read and hash off the first save |
| UTF-8 decoding keeps the read buffer, and one byte pass checks control characters and line endings; a UTF-8 save without BOM writes the text's own bytes | `markie-core/src/formats.rs`, `document.rs` | Two copies and two char-by-char passes fewer |

What keeps a save exact:

- One save runs at a time. A save asked for while one runs writes the newest text after it.
- Typing during a save keeps the edited marker, since the save wrote the text as it was when it started.
- Quitting, closing the window, opening another document, a reload and every save on the main thread wait for a running save to finish (`wait_for_save`).
- The disk poll skips while a save runs, so Markie's own write is never taken for an outside edit.
- History reads the old bytes before the new file replaces them, and dates the version from the old file's modified time.
- After one 100 MB bench save the file held exactly the expected bytes, the History version was byte for byte the original, and the last-write hash matched the file.

Tests: `markie-core` covers exact bytes in UTF-8, UTF-8 with BOM and UTF-16, the version kept and not duplicated, a large text, autosave drafts kept on failure and cleared on success, and a running save waited for (`finishing_a_running_save_waits_for_the_bytes`). The gpui-base patch is checked row for row against the old loop (`unwrapped_rows_match_the_per_row_loop`), and gpui-base's 445 input tests pass with it.

### What else was running

The Mac was never quiet. Load averages were 140 to 570 on 18 cores during the runs: other agents' Rust builds and tests, iOS simulators, Spotlight, and this branch's own `cargo test --workspace` for the first round. Kirby's own Markie was open and was not touched. Both apps ran under the same load, taking turns run by run, so the comparison holds better than the absolute numbers.

### How it was measured

Nothing was shown on screen and no input reached Kirby's display. The frontmost app was checked before and after every run.

- **Markie RS**: a release build with `--features scene`, the `doc` scene with `bench: true` (`scene.rs` `doc_bench`). The window is hidden, so GPU presentation is not in any figure.
- **Electron**: `rust/scripts/bench/electron-large/main.cjs` runs Electron 42.11.18 with the checkout's real preload, its renderer built by Vite, and main's own read and save modules (`doc-tiers`, `disk-memory`, `history`, `atomic-write`). The window is offscreen and the app is an accessory, so it never shows or activates. Input goes through `webContents.sendInputEvent`. Every other IPC channel answers null; the registry row a large open writes is skipped, which flatters Electron slightly.
- **First paint**: Markie RS, `open_path` to the end of the first frame showing the document, at launch (`MARKIE_RS_PERF`). Electron, main receiving `get-initial-file` (it reads the file then) to the frame after the first line of text appears. Both include reading the file.
- **Editable**: until a keystroke typed at once lands on screen. Markie RS opens synchronously, so it is first paint plus the first keystroke's frame.
- **Peak RSS**: sampled every 100 ms over each app's whole process tree for the whole run (open, typing, scrolling, save). Electron's four processes are summed.
- **Scroll**: 600 frames that sweep the document from top to bottom. Each frame's main-thread cost: Markie RS, setting the offset to the end of the frame's paint; Electron, setting `scrollTop`, CodeMirror's scroll handler and forced style and layout (paint not included, which flatters Electron).
- **Typing**: 30 keys at the start, then 30 at the end of the document. Markie RS, keystroke to the end of the frame's paint. Electron, from Chromium's own trace: the renderer main thread's busy time from the keydown to the end of the frame's commit, with idle time left out. Waiting for the next frame is in neither.
- **Save**: Markie RS, its ⌘S function until the save has landed: written, recorded as saved, and the frame after drawn. A large document saves on its own thread, so the main thread's share is reported apart (`save_main_ms`). An autosave still running from the typing finishes, untimed, before ⌘S. Electron, the menu's save sent to the page until main's write finished: the page's save, IPC, the snapshot, the atomic write.

Run it again:

```sh
S=<scratch>
python3 rust/scripts/bench/gen-large.py $S/fx
mkdir -p $S/esrc && git -C <electron checkout> archive HEAD | tar -x -C $S/esrc && ln -s <electron checkout>/node_modules $S/esrc/node_modules
cat > $S/esrc/vite.bench.config.ts <<'TS'
import base from "./vite.config";
export default { ...base, cacheDir: process.env.BENCH_VITE_CACHE, build: { ...base.build, outDir: process.env.BENCH_OUT } };
TS
(cd $S/esrc && BENCH_VITE_CACHE=$S/vite-cache BENCH_OUT=$S/electron-out npx vite build --config vite.bench.config.ts)
# Electron 42.11.18 for darwin-arm64 from its GitHub release, checked against node_modules/electron/checksums.json, unzipped to $S/electron
(cd rust && cargo build --release -p markie-app --features scene)
python3 rust/scripts/bench/large-docs.py run $S --runs 3    # about 60 minutes under load; resumes if stopped
python3 rust/scripts/bench/large-docs.py summary $S
```

## Status

Not finished. The fixes are in and profiled, but the final before-and-after run against Electron has not run yet. For about six hours this Mac had 0 to 15% idle CPU from other agents' Rust builds and iOS simulators, and once rebooted. A timed launch in those conditions measures the other agents, so the run waits for at least half the CPU to be idle before each sample, and that never happened for long enough.

The verdict so far:

- **Open of large files: fixed, and now well ahead.** 10 MB went from 8.4 s to 142 ms of open work; 900 KB rich from 730 ms to 146 ms. Both are profiled single launches, not yet the 5-run table.
- **Launch: not yet proven 2x.** Before the fixes Markie RS reached a full frame in 207 ms on a fresh data folder and 355 to 462 ms once a Library snapshot existed; Electron took 418 ms. The snapshot cost and 120 to 150 ms of other startup work are now off the launch path, but the 2x line (209 ms) needs the final run to confirm.
- **Memory:** Markie RS used half of Electron's RSS on small files, but 3 GB on 10 MB. That came from the soft wrap layout cache, which the large-file fix removes. To be confirmed by the final run.
- **Idle CPU:** 0.0% against Electron's 0.2% with a 10 KB file. With a 10 MB file Markie RS hashed the file every second; that is fixed.

### Run the final comparison

On a quiet Mac (no other agent building):

```sh
cd rust && ./scripts/bundle-mac.sh && cd ..
MARKIE_BENCH_RS_BEFORE="$PWD/.autoloop/runs/perf/bin-before/Markie RS.app" \
  python3 rust/scripts/bench/bench.py all --apps electron,rsb,rs --label final
```

`bin-before` is a copy of the build at 57b2342 plus the instrumentation, made before any fix. Build it again from that commit with `perf.rs` if the folder is gone. About 40 minutes.

## Baseline, before the fixes

Run on 2026-11-21 at normal load, 5 runs each, median (min to max). Electron 0.9.7 against Markie RS at 57b2342.

### Launch to first full frame, ms

| Fixture | Electron 0.9.7 | Markie RS | Ratio |
|---|---|---|---|
| 10 KB Markdown | 418 (416 to 450) | 373 (207 to 462) | 1.1x faster |
| 1 MB Markdown | 755 (730 to 805) | 856 (813 to 872) | 0.9x, slower |
| 10 MB Markdown | 937 (812 to 980) | 8,645 (7,388 to 9,255) | 9x slower |
| 50-page .docx | 668 (613 to 961) | 391 (266 to 394) | 1.7x faster |

Markie RS's 10 KB spread is the Library snapshot: 207 ms on the first run, 355 to 462 ms once a saved snapshot was parsed on the main thread.

### Markie RS open work (start of `open_path` to the painted frame), ms

| Fixture | Before | After (one profiled launch) |
|---|---|---|
| 10 KB Markdown | 61.5 (27.4 to 81.1) | not yet measured |
| 900 KB Markdown, rich | 730 to 750 | 146 |
| 1 MB Markdown | 580 (553 to 594) | not yet measured |
| 10 MB Markdown | 8,358 (7,129 to 8,972) | 142 |
| 50-page .docx | 56.2 (41.0 to 58.0) | not yet measured |

### Memory after open, MB

| Fixture | Electron RSS | Markie RS RSS | Electron footprint | Markie RS footprint |
|---|---|---|---|---|
| 10 KB Markdown | 519 | 277 | 240 | 237 |
| 1 MB Markdown | 526 | 525 | 286 | 359 |
| 10 MB Markdown | 611 | 2,965 | 366 | 1,877 |
| 50-page .docx | 601 | 288 | 331 | 298 |

Electron's numbers add up its four processes.

### Idle CPU over 30 s, 10 KB file open

Electron 0.2% (0.1 to 0.3). Markie RS 0.0%.

### Keystroke to frame, Markie RS

10 KB file: 3.3 ms median (3.1 to 4.1 across runs). In a smoke run, 900 KB and 1 MB took 17 to 18 ms a key with frames of 1 to 4 ms; the rest was whole-document work in the edit handler, now deferred. The baseline runs for those two sizes lost their keystrokes to a focus failure and are not reported. Electron is not measured (see the method).

### Scrolling, Markie RS (smoke run)

1 MB (Source): 0.7 ms frame cost, frames every 8.3 ms (120 Hz), none over 16.7 ms. 900 KB (rich): 5.1 ms frame cost, also no slow frames. The rich editor's per-frame cost came from one element per off-screen block, now merged.

## Where Markie RS is not clearly faster, and the plan

| Area | Reason | Fix or plan |
|---|---|---|
| Launch, 10 KB | About 150 ms of GPUI and AppKit startup before any app code: keyboard layout, power observers, system font enumeration in `gpui_component::init`, window and Metal setup | App-side work is now off the launch path. The rest is in gpui-kit; ask upstream for lazy font enumeration and power observers, or carry a small patch |
| 1 MB and 10 MB in Source | Large files now open without soft wrap, because gpui-kit measures every line before the first frame. Electron's CodeMirror wraps lazily | Lazy, viewport-only wrapping in gpui-base's `TextWrapper`, upstream or patched; then turn wrap back on |
| Keystroke latency on Electron | Not measured | A CDP-based measure would change what it measures; left out |
| Index scan | Both apps stop at the same 30 s budget on a real home folder | The fixed 20,000-file tree in the benchmark compares their speed; pending the final run |


## Parity behaviour kept over speed

Merging the parity audit (1ef4318) brought features that need the whole text on every edit. Where they clash with the deferred edit path, parity wins:

| Case | What happens per keystroke | Cost |
|---|---|---|
| Split view (Source beside View) | Each side copies the other's whole text, compares it with the saved text and recounts words and the outline, as before the fix | Grows with the document again, as before the fix. Not measured in split view; the smoke run without split was 17 to 18 ms a key at 900 KB and 1 MB |
| A live collaboration room | Source edits go to the room with the full text; rich edits serialize the document | Same as split view, while a room is live |
| Everything else | Only the edited marker; the full-text work runs 150 ms after typing pauses | As fixed |

The crash journal never waits for the deferred work. An edit on the deferred path schedules the journal at once, 250 ms after the last edit (2 s past 256 K characters), as Electron does, timed from the length counted at the last pause. The journal reads the current text when it fires and stays off for large documents. `markie_core::drafts::JournalPacer` holds that timing; its tests show the journal written with no settle run.

Two smaller notes:

- With a scratch `MARKIE_RS_DATA_DIR`, the app now scans the data folder instead of the home folder (from the audit). The benchmark's launches therefore index only scratch files; its scratch `HOME` is a second guard.
- The Library's search now has a background body search from the audit (`doc_text::search_documents`). The per-keystroke instant filter still uses `SearchIndex`; the body search runs off the main thread and is not in the search table.

## Hot spots found and fixed

Found with samply on a release build with line tables (`profile.sh`, `hot.py`, `timeline.py`). Times are from single profiled launches.

| Hot spot | Where | Cost before | Fix | After |
|---|---|---|---|---|
| Soft wrap measured every line of the file with CoreText before the first frame | gpui-kit `TextWrapper`, Source editor | 5 s and about 2.5 GB for 10 MB | Files in the large tier (1 MB and up, Source only) open without soft wrap | 10 MB opens in 142 ms |
| Outline counted lines from the top of the file for every heading | `markie-core/src/outline.rs` | 2 s for 10 MB, on open and on every edit | Counts lines incrementally | Linear, a few ms |
| Rich editor measured all blocks in the first frame, and again on each resize | `markie-editor/src/render.rs` | 680 ms at 900 KB (2,400 blocks) | Measures what is near the screen, plus 48 more blocks a frame until all are known | 900 KB opens in 146 ms |
| One spacer element per off-screen block, laid out every frame | `markie-editor/src/render.rs` | 4 to 5 ms a frame at 900 KB | One spacer per run of off-screen blocks | See the scrolling table |
| Saved Library snapshot parsed on the main thread before the first frame | `workspace.rs` `Workspace::new` | Launch grew from 207 ms to 355 to 460 ms once a snapshot existed | Loaded, saved and indexed in the background | No longer on the launch path |
| Every keystroke serialized the whole document, compared it with the saved text and recounted words and headings | `workspace.rs`, `workspace/rich.rs` | Grows with the document; 17 to 18 ms key to frame at 900 KB and 1 MB in a smoke run, against 2 ms at 10 KB | The edited marker is set at once; the exact check, counts and outline run 150 ms after typing pauses | See the typing table |
| Library search lowercased every name, path and 8 KB snippet on every query | `markie-core/src/search.rs` | 100,000 rows and 32 MB of snippets per keystroke | `SearchIndex` keeps lowercase keys and the recency order per snapshot; ASCII terms match snippets without copying | See the search table |
| Format counts recounted over every Library row on every frame | `library.rs` | 100,000 rows a frame | Counted once per list | Off the frame path |
| Recent and Starred rows stat each file on the main thread | `workspace.rs` `refresh_lists` | 68 ms of the launch | Built in the background | Off the launch path |
| Menu bar built before the first window | `main.rs` | 50 to 80 ms of the launch | Built just after the first frame | Off the launch path |
| The 1 s disk poll read and SHA-256 hashed the open file every second | `markie-core/src/disk.rs` | 76 ms of main thread a second for 10 MB | Reads only when size or mtime moved; fast in-memory hash | Idle |
| Opening parsed the rich document twice and fed a Markdown preview that is never shown | `workspace.rs` `open_path` | A second full parse, and a background parse of 10 MB | One parse; no preview feed | |
| The statistics panel recounted the whole text every frame | `workspace/panels.rs` | Linear in the document, per frame | Uses the counts kept at settle | |


## How it is measured

Everything lives in `rust/scripts/bench/`. One command runs it all:

```sh
cd rust && ./scripts/bundle-mac.sh
MARKIE_BENCH_RS_BEFORE=<a saved older Markie RS.app> \
  python3 scripts/bench/bench.py all --apps electron,rsb,rs --label final
python3 scripts/bench/bench.py summary --label final
```

Leave out `MARKIE_BENCH_RS_BEFORE` and `rsb` to compare only the current build with Electron. Results land in `.autoloop/runs/perf/results/` (gitignored) as JSON; `summary` prints the tables below.

| Script | What it does |
|---|---|
| `bench.py` | Drives every measurement, keeps the screen rules, writes results and tables |
| `gen-fixtures.py` | Deterministic fixtures: 10 KB, 900 KB, 1 MB and 10 MB Markdown, a 50-page `.docx`, and a 20,000-file folder tree |
| `firstframe.swift` | Watches one PID's window with `CGWindowListCreateImage` and reports when it first showed its final content |
| `postscroll.swift` | Wheel events for `act.sh <pid> scroll`; stops if the pointer leaves that window |
| `electron-index.cjs`, `asar-extract.cjs` | Run the installed Electron app's own `mdindex.js` and Library filter in Node |
| `profile.sh`, `hot.py`, `timeline.py` | A samply profile of one launch, its hottest functions, and what the main thread ran in each 10 ms |

### The measurements

- **Launch to first full frame.** The app is started with the fixture on the command line, under the shared screen lock. `firstframe` polls the window about every 16 ms. The first frame is the first capture whose document area already matches the settled window. Both apps are timed this way, from the same spawn. This is cold launch with a warm disk cache: one untimed launch of each app comes first.
- **Open.** The same launch, per fixture. Markie RS also reports, through `MARKIE_RS_PERF=1`, the time from the start of `open_path` to the end of the paint that shows the document.
- **Memory.** RSS and physical footprint one second after the first frame, summed over the app's whole process tree (Electron runs four processes).
- **Idle CPU.** With the 10 KB file open, after the startup index scan finishes, CPU time over 30 seconds, all processes.
- **Keystroke to frame (Markie RS).** `act.sh` types 44 characters at the end of a line. `MARKIE_RS_PERF=1` timestamps each keystroke as GPUI receives it and the end of the next painted frame. Frame cost is the main-thread time from the start of that frame's render to the end of its paint. Electron's typing latency is not measured: there is no comparable hook without a debugging protocol that changes what it measures.
- **Scrolling (Markie RS).** 240 wheel events 8 ms apart, down then back up. Each painted frame during the scroll logs its cost and the gap since the previous frame.
- **Index and search.** Both apps' own index code scans a fixed 20,000-file tree to completion, then the real home folder (read only). Both stop the home scan at their 30-second budget, so that row compares files found. Search runs five queries against the scan: Markie RS's `SearchIndex::search`, as the Library calls it per keystroke, and Electron's Library filter from `browse-view.tsx`. Electron's React re-render after the filter is not included, which flatters Electron.

Each number is the median of 5 runs, with the minimum and maximum in brackets.

### Rules the scripts keep

- Every app is launched directly, so the script knows its PID, and only that PID is ever signalled. Nothing is addressed by name.
- Electron is always started as `Markie --user-data-dir=<scratch> <fixture>`.
- Only fixtures passed on the command line are opened. No capture of Electron's Browse, Search or Library lists, and no capture of Markie RS's window is saved, because its Library lists file names from the home folder.
- The Markie RS data folder is scratch, seeded so it never imports the Electron registry.
- Other agents build Rust on the same Mac. Apps take turns run by run, each sample waits for the 1-minute load average to fall under the core count, and each result records the load it ran under.

### Instrumentation

`MARKIE_RS_PERF=1` turns on `crates/markie-app/src/perf.rs`. It writes `markie-perf {json}` lines to stderr: `main`, `first_paint`, `open`, `key`, `scroll_frame` and `scan`. Off, it costs one atomic load per call and draws nothing.

## The CSV table: 100,000 rows

Date: 2026-11-24, branch `t3/markie-rs-csv-table`. The file is the one Electron's own test builds: `id,name,amount,note` and 100,000 rows like `7,Name 7,10.50,"note, 7"`, 4.0 MB. The Mac was busy while this ran (1-minute load 70 to 100), so the numbers are on the slow side for both apps.

| | Electron (PR #149, headless Chromium) | Markie RS |
|---|---|---|
| Open to the first cells | 114 ms (43 ms of it the parse) | 47 ms, 47 to 63 over 7 opens (3.5 ms of it the parse) |
| Sort a column | 65 to 77 ms | 11 ms by number, 17 ms by text |
| Filter | 17 ms | 9 ms |
| Scroll | 60 fps | 1.5 ms a frame on average, 2.2 ms the slowest of 600; none over 16.7 ms |

What the Markie RS numbers are: main-thread time from the action to the end of the frame it causes, in a release build. Open is `open_path` to the first frame with cells: the file read and decoded, the table parsed, the columns measured, the window rendered, laid out and painted. Sort and filter are the model's work plus that frame. Scroll is 600 frames 240 points apart through the whole file. The window is hidden (scene mode), so presenting the frame on the GPU is not included, and the scroll figure is frame cost, not a measured frame rate on a display.

The model alone, best of 9 (`times_100_000_rows`): parse 3.5 ms, serialize 0.6 ms, sort by number 6.4 ms, sort by text 11.6 ms, filter 5.4 ms.

### The CSV sheet

Date: 2026-11-24, branch `t3/markie-rs-csv-sheet`: the table redrawn as a spreadsheet (AUDIT-EDITORS.md section 7b). The same file and the same run, on the binary before the change and the one after, turn about, twice each. The Mac was busier still (1-minute load 110 to 120), so read the two columns against each other, not against the table above.

| | Before (the table) | After (the sheet) |
|---|---|---|
| Open to the first cells | 42 to 47 ms | 46 to 50 ms |
| Sort a column | 10 to 11 ms by number, 16 ms by text | 12 to 13 ms by number, 18 to 19 ms by text |
| Filter | 8 to 9 ms | 11 ms |
| Scroll, a frame on average | 1.4 to 1.6 ms, 2.2 ms the slowest of 600 | 2.2 to 2.3 ms, 3.1 ms the slowest of 600; none over 16.7 ms |

Every figure is 1 to 3 ms higher, and all of it is the frame, not the model: the model's own times (`times_100_000_rows`) did not move (parse 3.2 ms, serialize 0.6 ms, sort 5.9 ms by number and 10.5 ms by text, filter 4.7 ms). A frame costs about 0.7 ms more because there is more in it. Rows are 24 points tall where they were 30, so a quarter more of them are on screen; each visible cell is read for how it is drawn (number, date, link); the cells that line up on the right are shaped with tabular figures; the empty sheet's lines, the name box, the formula bar and the sheet tab are drawn. Sort, filter and open each end in one such frame. Electron's sheet (PR #154, headless Chromium, 100,000 rows by 8 columns) holds 60 fps as its table did, 17.0 ms a frame against 16.7.

Run it again:

```sh
(cd rust && cargo build --release -p markie-app --features scene)
rust/scripts/screen/scene.sh csv out.png light '{"bench":true,"timeout":120}' rows-100k.csv   # markie-csv-bench lines in the scene log; keep SCENE_HOME to read it
(cd rust && cargo test --release -p markie-core csv_table::tests::times -- --ignored --nocapture)
```

## The Recent page: 200 documents with live previews

Date: 2026-11-26, branch `t3/doc-card-previews`. Each Markdown card draws its document with the reader itself (`doc_mini.rs`) and scrolls through its first two pages. 200 made-up documents (`many-fixture.py`: 70% Markdown from a few lines to several pages, the rest text, CSV, JSON and PDF), window 1440 by 1000, two runs.

| | Markie RS |
|---|---|
| Open, first frame (every thumbnail and live view dropped first) | 4.6 to 4.9 ms |
| Open, until every card on screen has its preview | 94 to 97 ms over 4 frames; the slowest frame 17 ms |
| Scroll the page: one trackpad gesture across the cards, 600 events 40 points apart | 8.3 to 8.5 ms a frame on average, 13.8 to 14.3 ms at p95, 20 ms the slowest; 7 to 9 of 600 over 16.7 ms |
| Scroll one card's preview, to its end and back | 6.1 ms a frame on average, 8.1 to 8.3 ms at p95; none over 16.7 ms |
| Live views held | 48, the cap |
| Memory (RSS) at the end | 232 to 236 MB |

The scrolls are real wheel events dispatched to the window, so they go through the grid's router and the page's own scroll as a person's would. The bench checks the latch too: the page gesture moved the page 9,121 points and no preview; the preview gesture moved its card to the end (417 points) and the rest of the gesture moved the page (756 points).

What keeps it there: a card more than a screen from view draws only its outline; a card a screen away has its live view made and loaded, but only a card on screen draws it; a live view draws only the blocks in the card's window and moves itself, so it never lays out two pages to show 150 points; at most 6 new views are made a frame; the pool holds 48 and drops the least recently drawn. The first try, which drew every card in full and two pages per live view, cost 50 to 60 ms a frame.

Run it again:

```sh
python3 rust/scripts/screen/scene/many-fixture.py $S 200
SCENE_HOME=$S/home MARKIE_RS_SCENE_SIZE=1440x1000 rust/scripts/screen/scene.sh recent out.png light \
  "$(python3 -c "import json;d=json.load(open('$S/many.json'));print(json.dumps({'recents':d['recents'],'bench':True}))")"
grep markie-recent-bench $S/home/scene-recent.log
```

### 2026-12-21: scrolling beyond 200 documents

The Mac Recent page now reads the full ordered history. The first 200 rows
can appear before the remaining file metadata checks finish. Only the
nearby cards request file previews, and list mode requests none. Whole
off-screen rows are replaced by their height. The keyboard, selection and
filters still use the complete order. Moving a Markdown card reuses its
prepared text, with a fresh position and clipping mask on each draw.

Compared with `303b651e` on the same Mac, using the release scene above
in dark mode, five columns, requested 1900×1140 (macOS constrained the
window to 1728×1084 points). Make a fresh scratch home for each run.
These are main-thread draw timings, excluding GPU presentation.

| 600 wheel events per run | Page frame p95, ms | Frames over 16.7 ms | End RSS |
|---|---|---|---|
| Before, 200 documents | 15.205, 15.702, 15.364 | 42 / 1,800 | 237–239 MB |
| After, 200 documents | 10.677, 10.461, 10.321 | 0 / 1,800 | 222–226 MB |
| After, 1,250 documents | 10.684 | 0 / 600 | 229 MB |

The median p95 fell 32%. In each run the page gesture moved no preview,
and the preview gesture handed off to the page at its end. The 200-file
page reached its end at 9,037 points; the longer history continued through
the entire 12,000-point gesture. The scene wrapper reported physical pointer
movement during some runs; the hidden window completed its own dispatched
events and recorded all frames before the wrapper's post-run check.

For the longer case pass `1250` to `many-fixture.py`. With the same rows,
replace `bench: true` in the scene arguments with `"scroll_y": 9450` to
check the old cutoff or `"scroll_y": 999999` to check the final partial row.

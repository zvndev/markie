# Word fidelity: how Markie RS draws Word files against Word

Tasks: ENG-9515 (phase 1) and ENG-9524 (phase 2, lane R), under ENG-9427. Kirby: "word docx styling is pretty rough in comparison to how word and google docs renders it, we can definitely improve massively."

Phase 1 built a way to compare, ranked the gaps, and fixed the top ones that sit outside lane M's code. This page is the ranked list, the font options and the plan for phase 2. Phase 2's lane R, text and fonts, is [below](#fixed-in-phase-2-lane-r).

## Summary

- **Fixed in phase 1:** thirteen gaps, most of which touch every Word file. Theme fonts, Word's line and paragraph spacing, list markers, table styles, indents, borders and shading, run effects, tab stops, content controls, pictures in files with a floating picture, text boxes printed twice, bold headings and link looks.
- **Fixed in phase 2, lane R:** ten more. Caladea 1.002 for Cambria, the file's own colors on Light Paper, character spacing, scale and kerning, Word's underline kinds and text effects, nested tables, footnote and endnote marks with the notes at the end, pictures in the line, drop caps, bar tabs and right-to-left paragraphs.
- **Still open:** real pages, headers and footers, floating objects (text boxes, shapes, cover pages), notes at the page foot and columns. Pages, headers and footers are lane P; floating objects are lane Q.
- **Fonts:** Carlito for Calibri, the metric-compatible Caladea 1.002 for Cambria (bundled in phase 2), Source Sans 3 for Aptos. Details in [Fonts](#fonts).

![A made-up report: LibreOffice with Word's fonts, Markie before, Markie after](word-fidelity/22-mixed-report.png)

## How to compare

| Piece | Where | What it does |
|---|---|---|
| Corpus | `rust/scripts/word-fidelity/corpus.py` | Builds 41 made-up Word files, one or more per styling feature, into `rust/crates/markie-office/tests/fixtures/word-fidelity`. Deterministic: two runs give the same bytes. |
| Harness | `rust/scripts/word-fidelity/harness.py run` | Draws every corpus file, and Word's own templates on this Mac, in LibreOffice and in Markie. Writes side-by-side pictures and `REPORT.md`. |
| Before and after | `harness.py compare BEFORE AFTER` | LibreOffice, Markie before and Markie after in one picture per file. |
| Markie's half | `rust/scripts/ios-word-fidelity.sh` and `WordFidelityOTests` (iPad branch) | Seeds the files on the simulator named by `MARKIE_SIM_DEVICE` and shoots each one at 75% zoom on light paper, with no keyboard over the page, in one launch per file. |
| Engine tests | `rust/crates/markie-office/tests/docx_word_fidelity.rs` | Every corpus file opens and saves its original bytes, and each look is read from it. |

Run it from the iPad branch, with the app installed by `scripts/ios-sim.sh run`:

```sh
MARKIE_SIM_DEVICE="Markie iPad O" python3 rust/scripts/word-fidelity/harness.py run --out /tmp/wf-run
```

- The reference is LibreOffice 26.8 headless, on a scratch profile, drawing with Word's own fonts from Word.app. It is a stand-in for Word: it agrees with Word on fonts and styles and differs in small ways on table autofit and line breaking.
- Word's templates stay local. The harness builds a sample from each style set and from the building blocks, and never commits them or a picture of them: they are Microsoft's and the repo is public.
- The Word view is the same code on the Mac and the iPad, so the simulator shots stand for both. The fonts differ: see [iPad and Mac fonts](#ipad-and-mac-fonts).

## How often real documents hit each gap

Frequency is an estimate in four bands, from what Word puts in new documents and in its galleries:

| Band | Meaning | Evidence |
|---|---|---|
| Every file | Word writes it into every new document | `Normal.dotm` and the theme: theme fonts, 1.08 or 1.15 line spacing, space after |
| Most | Most business documents | Lists, tables, page breaks, headers and footers, page numbers |
| Common | A large minority | Tabs, pictures, footnotes in reports and legal text |
| Occasional | Some document types | Text boxes and cover pages (17 of Word's 19 cover pages are floating text boxes and shapes), columns, nested tables |

Measured in Word's English building blocks on this Mac:

| Gallery | Items | Floating text box or shape | Tab stops | Page number field |
|---|---|---|---|---|
| Cover pages | 19 | 17 | 0 | 1 |
| Headers | 35 | 10 | 10 | 8 |
| Footers | 31 | 7 | 10 | 10 |
| Tables of contents | 40 | 0 | 2 | 0 |
| Watermarks | 12 | 12 | 0 | 0 |

Theme fonts in Word's 252 local templates: Calibri body in 241, Calibri Light headings in 142, Cambria headings in 99.

## Fixed in phase 1

Each fix has a test. Before and after pictures of six made-up corpus files are [below](#before-and-after) and in [word-fidelity/](word-fidelity/).

| # | Gap | Word | Markie before | Hits | Fix |
|---|---|---|---|---|---|
| F1 | Theme fonts | Calibri, Aptos, Cambria from the theme | Every theme font unresolved under `themeFontLang en-US`, so everything drew in Georgia | Every file | `docx/parts.rs`: a Latin-script language picks the theme's Latin face |
| F2 | Line and paragraph spacing | Each font's own single line times the multiple; no space after unless set; space before adds to space after | Size times the multiple, 1.4 default, 8 pt after every paragraph, CSS margin collapse. A Calibri page was 18% shorter than Word's | Every file | `layout.rs`, `flow.rs`: Word's rule, exact and at-least heights, contextual spacing |
| F3 | Aptos and Calibri Light | The Microsoft fonts | No stand-in, so both fell back to Helvetica, 4.1% wider than Aptos | Every file from Word 2013 on | `markie-core/src/fonts`: Source Sans 3 and Carlito on screen, both already bundled |
| F4 | List markers | The level's own text, format and font, in the hanging indent | A Georgia bullet or "1." at a fixed 24 px a level | Most | `docx/display.rs` reads `a.`, `iv.`, `1.1.`, `Article I.`, Symbol and Wingdings bullets, counted the way Word continues and restarts |
| F5 | Tables | Grid widths, style borders and banding, cell margins, merges | Chromium's automatic layout, 1 px grey rules, no fill | Most | `docx/display.rs`, `view_word.rs`. A table style's header row and first column no longer cancel each other's bold, and half-point rules draw at a full pixel |
| F6 | Indents, borders, shading | Left, right, first-line and hanging indents; boxes, rules and fills | Flush left, no borders, no fill | Common | `docx/display.rs`, `view_word.rs`, `view.rs` |
| F7 | Run effects | Strike, double strike, highlight, run shading, super and subscript, raised text, caps, small caps, hidden text | None drawn | Common | `docx/display.rs`, `view.rs`, `text.rs` |
| F8 | Tab stops | Left, center, right and decimal stops, with dot, hyphen and underscore leaders; default stops every half inch | A tab drew as one space | Common | `docx/display.rs`, `flow.rs`, `view.rs`. Text lined up on a right, center or decimal stop stays on its line, even when the stop sits on or past the margin |
| F9 | Content controls | A table of contents or cover page inside a content control shows its blocks | The blocks were dropped | Common | `docx/mod.rs` |
| F10 | Pictures beside a floating picture | Every picture drawn | One floating picture or shape hid every picture in the file | Occasional | `docx/media.rs`: a lenient display reader. The file still opens read-only |
| F11 | A text box's text | Once, in its box | Twice, inline, from Word's `mc:Choice` and `mc:Fallback` copies | Occasional, and every cover page | `docx/mod.rs`: the fallback copy is skipped. The box itself is rank 3 |
| F12 | Heading weight | Plain in Word 2013 and later; bold only where the style says so | Every Heading 1 to 6 bold, Electron's fallback | Every file from Word 2013 on | `layout.rs`: the fallback applies only to a Word file with no styles |
| F13 | Link looks | From the Hyperlink character style; a table of contents' entries are plain, though their text is in that style | Every hyperlink blue and underlined, and every table of contents entry too | Common | `layout.rs`, `docx/display.rs`: a styled Word file's links take their style's look, and an entry in a `toc 1` to `toc 9` paragraph is drawn plain |

Small differences left after these fixes, all against LibreOffice:

- Aptos paragraphs sit a little taller. Markie takes Aptos's single line from its Windows metrics (1.28 of the size); LibreOffice seems to use its typographic ones (1.22). Word's own PDFs will say which is right.
- A list marker wider than its hanging indent, such as `1.1.1.`, runs into its text. Word moves the text to the next tab stop.
- The third-level bullet of Word's default list, a small Wingdings square, draws larger than in LibreOffice.
- A dot leader can start up to one and a half dots after the text, since its dots end exactly on the stop.
- A light run color, such as an accent at 40% lighter, draws darker than Word draws it. That is on purpose: the view keeps Electron's rule (`colors.rs`, from `word-colors.ts`) that darkens a color under 3:1 contrast with the page. Phase 2 changed this on Light Paper (R2).

### Before and after

Each picture is LibreOffice with Word's fonts on the left, Markie before phase 1 in the middle and Markie after on the right, drawn on the iPad simulator at 75%.

Tab stops and leaders (F8):

![06-tabs-breaks](word-fidelity/06-tabs-breaks.png)

A table of contents in a content control, with plain entries and right-aligned page numbers (F8, F9, F12, F13):

![21-table-of-contents](word-fidelity/21-table-of-contents.png)

List formats (F4):

![09-numbering](word-fidelity/09-numbering.png)

Paragraph borders and shading (F6):

![08-borders-shading](word-fidelity/08-borders-shading.png)

Run effects (F7). Character spacing, underline styles and outline are rank 11 and 12:

![04-run-looks](word-fidelity/04-run-looks.png)

Editing is unchanged. Everything above is display only: the engine fills `RunDisplay`, `ParagraphDisplay`, `TableDisplay` and `CellDisplay`, and no edit path reads them. An untouched or reverted file still saves its original bytes, which the corpus test checks for all 28 files.

## Fixed in phase 2

### Lane Q: floating objects (ENG-9523)

| # | Gap | Word | Markie before | Hits | Fix |
|---|---|---|---|---|---|
| Q1 | Text boxes (rank 3) | A box at its anchor, with its fill, outline and its own paragraphs | The box's text ran on inline at the start of the paragraph that held it, with no breaks between its paragraphs | Occasional, and every cover page | `docx/drawing.rs` reads each box once, with its insets, top, middle or bottom text and its paragraphs and tables as blocks of their own. `view_float.rs` draws it. Word 2007's VML boxes too, also in a file whose only other drawing is an editable inline picture |
| Q2 | Shapes and groups (rank 3) | Drawn at their anchor | Not drawn | Occasional, and every cover page | `docx/drawing.rs`: the common preset shapes drawn exactly (rectangles, rounded and snipped rectangles, ovals, lines, triangles, arrows, pentagons, chevrons, stars and more), any other as its box; custom geometry with its guide formulas, curves and arcs; rotation and flips; groups mapped from their own space; solid and gradient fills, lines and dashes; theme colors with Word's tints, shades and luminance |
| Q3 | Cover pages (rank 3) | A page of boxes and shapes placed against the page, then the document on the next page | Their text in a run of short paragraphs, and with a line break in any box, no page breaks at all: every cover's objects fell on the first page | Every cover page | Objects placed against the page or its margins sit on the page that holds their anchor. With no pages yet, the text after a cover's page break starts below its lowest object. A read-only file whose breaks the strict reader refuses (a line break in a text box, a page break in a hyperlink) still shows its page breaks, read as the snapshot reads its runs |
| Q4 | Floating pictures (rank 6) | At their anchor, in front of the text or behind it | Inline in their paragraph; a picture behind the text was left out | Occasional | Drawn at the anchor, behind or in front of the text in the file's order. The file still opens read-only |
| Q5 | Chart and SmartArt fallbacks (rank 14) | Drawn | Not drawn | Occasional | A drawing the reader does not know (a newer chart type, an object) draws the fallback the file carries for it, where it has one |

The objects take no part in the text's layout, with one exception until text wrap exists: an object the text wraps around (square, tight, through, top and bottom), and a shape inline in the text, keep room above their paragraph, so the text runs below them as top and bottom wrap has it. That room is counted on top of the blocks' measured heights (lane M's `sheet.rs`), so a block's cached height is its own. An object whose anchor block is a spacer still draws when its box is near the view. Headless tests in `view_float.rs` check that objects sit where drawing every block puts them, including after a far jump of the caret, a switch between Page and Continuous view and a zoom step taken while blocks are still being measured.

Text taller than its box starts at the box's top and is hidden at its foot, as in Word, whatever the box's vertical alignment.

A damaged or hostile file still opens. A guide formula with a value that is not a number fails, as an unknown formula does. An arc of more than one turn draws one turn and ends where the whole sweep ends. Every offset, size, distance and point of an object is held to Word's own 25,400,000 EMU limit (2,000 points), so the room kept above a paragraph stays finite. `tests/docx_floats_malformed.rs` checks each.

New corpus files: `25-text-box-paragraphs` (a tinted box and a Word 2007 box), `26-shapes` (preset shapes, a dashed rule, a group with custom geometry, an inline star), `27-cover-page` (a made-up cover in a content control, with a line break in a box, and a tab placed against the second page), `28-pictures-front-behind`, `29-chart-fallback` (a chart in a type the reader does not know, with its fallback picture, and an older VML picture) and `30-vml-text-box` (a Word 2007 text box as the file's only floating object, beside an inline picture).

Before and after on the iPad simulator, 75% zoom, light paper. The cover's and the pictures' shots are cut from the first screen: `harness.py` finds the paper by its white rows, which a page-wide band or a large picture hides.

![25-text-box-paragraphs](word-fidelity/25-text-box-paragraphs.png)

![26-shapes](word-fidelity/26-shapes.png)

![27-cover-page](word-fidelity/27-cover-page.png)

![28-pictures-front-behind](word-fidelity/28-pictures-front-behind.png)

![29-chart-fallback](word-fidelity/29-chart-fallback.png)

Word's own cover-page building blocks, drawn locally and not kept here, now read as covers, each on its own page.

Left after lane Q, and why:

- **Square, tight and through wrap.** Text runs below the object instead of beside it. Wrapping needs per-line exclusions in `flow.rs` (lane R): `FlowText` would take the boxes of the paragraph's objects as left or right exclusions over a range of lines, and the view would drop the room it keeps above the paragraph.
- **Pages.** The explicit page breaks stand in for pages, and the cover rule keeps a cover readable. Lane P will need: each object placed against the page that holds its anchor (`FloatTop::Page` is in points from that page's top, against the last section's page today), the section's own page box, and the room logic in `view_float.rs` (`pad_blocks`, `page_bottoms`) dropped. Objects and watermarks in headers and footers need drawing.rs run over the header and footer parts.
- **SmartArt and plain charts.** Word writes no fallback picture for either. SmartArt carries its shapes in its drawing part (`dsp:drawing`), which needs DrawingML text runs to draw; a plain chart needs a chart renderer.
- **Theme colors in a remapped file.** DrawingML's `dk1`, `lt1`, `dk2` and `lt2` go through the file's `w:clrSchemeMapping`, but only `tx1`, `bg1`, `tx2` and `bg2` should. It differs only in a file that remaps them, such as one written for a dark page. The fix needs `ThemeResolver` in `docx/parts.rs` to keep the theme's own palette beside the mapped one.
- **Smaller gaps.** Objects in a table cell sit against the table's top. Pictures and text boxes are drawn unrotated (shapes rotate). Shadows, glow, 3D, picture crops, pattern and picture fills, vertical text, and VML groups and freeforms are not drawn. In Continuous view, objects keep their page positions against the text column.

Rank 9, the picture frame, moved to lane R.

### Lane R: text and fonts (ENG-9524)

Ranks 4, 5, 8 to 12, 15 and 17 below, and two calls Kirby made. Each fix has an engine test in `docx_word_fidelity.rs` or a view test in `text_look_tests.rs`, and its own corpus file, 31 to 37.

| # | Gap | Word | Markie before | Fix |
|---|---|---|---|---|
| R1 | Cambria's stand-in (rank 10) | Cambria | Caladea 1.001, 4.15% narrower on Basic Latin, so Word 2007 to 2010 headings wrapped early | The ChromeOS Caladea 1.002 (Apache-2.0), as wide as Cambria on every Basic Latin letter. `rust/scripts/word-fidelity/build-caladea.py` rebuilds the four files from Google's ChromiumOS mirror, checks the archive's SHA-256 and subsets them as the other fonts are cut, and its `LICENSE.txt` says so, as Apache-2.0 asks of changed files. 64 KB, down from 73 KB |
| R2 | Run colors on white paper | The run's own color | A color under 3:1 contrast with the page was darkened | Light Paper draws the file's own colors, as Word does on its white page (`colors.rs` `ColorRule`). The theme's paper keeps the darkening. Text on a text box's or shape's fill keeps the file's colors on every paper, since the fill is the file's too (`view_float.rs`). Kirby's call |
| R3 | Character spacing, scale and kerning (rank 11) | `w:spacing` after every character; `w:w` widens or narrows the letters; pairs kerned only where `w:kern` asks, at that size and up | Ignored, and every run kerned | `flow.rs`. Runs Word does not kern are drawn unkerned: each glyph starts where the advances before it end, since CoreText ignores the `kern` feature switch through GPUI (measured: no change). Word 2013's Title now tightens by half a point |
| R4 | Underline kinds and colors (rank 12) | Double, thick, dotted, dashed, long dash, dot dash, dot dot dash, wavy, double wavy, the heavy kinds, words only, and `w:u`'s own color | One 1 px line in the text color | `flow.rs` draws them a tenth of the size below the baseline and about a sixteenth thick, unbroken across the gaps of a justified line, and not under the spaces a line wraps after. A stroke joins the next word where that word is drawn, so it runs under right-to-left words too. Waves are as small as LibreOffice's, about three device pixels tall |
| R5 | Outline, shadow, emboss and engrave (rank 12) | Drawn | Plain text | Copies of the letters under them, as LibreOffice draws them: a light gray shadow down and right, hollow letters for outline, black text turned to the paper over a dark copy for emboss and engrave. Copies sit one device pixel out at body sizes |
| R6 | Nested tables (rank 4) | A table inside a cell | Not drawn | The engine lists a cell's paragraphs and tables in order (`TableCell::blocks`); `view_word.rs` draws tables in cells, up to 8 deep |
| R7 | Footnote and endnote marks (rank 5) | A raised mark in the text; notes at the page foot and the end | Neither drawn | `docx/notes.rs` numbers the marks as Word does: footnotes 1, 2, 3 and endnotes i, ii by default, or the file's format and start, and custom marks. A start past 32767 is held there, as is a letter or Roman mark's number, so a file cannot overflow the count or build a mark megabytes long. The marks sit in the text, and the notes are drawn at the end of the sheet under Word's short separator rule, footnotes first. Notes at the page foot come with lane P's pages |
| R8 | Small inline pictures (ranks 8 and 9) | On the text's baseline, with no frame | Above the text, in Electron's picture button with a 1 px border and 10 px margins | A picture in a line is an object in it (`FlowObject`): it stands on the baseline and the line grows to hold it. A line can break on either side of a picture, as Word's do, and a picture wider than its line shrinks to the line, keeping its shape. An anchored picture is still drawn above its paragraph until lane Q places it, now without the frame and margins |
| R9 | Drop caps (rank 15) | A letter as tall as the first lines, which run beside it | A paragraph of one large letter | The next paragraph draws the letter's own paragraph in the letter's place and moves its first lines in, so a caret, selection or marked text in the letter shows there and a click on the letter lands in it. A letter in the margin leaves the text in place |
| R10 | Bar tabs and right-to-left paragraphs (rank 17) | A rule at each bar tab; a right-to-left paragraph starts at the right | Bar tabs skipped. Hebrew and Arabic words were garbled: a word's glyphs were split out of order. A debug build crashed on corpus file 37 | Bar tabs draw as rules down the paragraph. A right-to-left paragraph starts at the right, mirrors left and right alignment as LibreOffice does, and reads each line from the right. Right-to-left words are shaped whole, and each keeps its space on the side toward the next word. Latin text inside a right-to-left control (an override, embedding, isolate or mark) is shaped the same way, since its glyphs also run backward |

Left, and why:

- **Scale above 100%** spreads the letters apart instead of widening them, and scale below 100% draws the letters smaller, so they are shorter too. GPUI cannot stretch a glyph. Line breaks match Word, since the widths do.
- **Right-to-left text** is ordered a word at a time: Latin words and numbers inside it keep their order, but this is not the full Unicode bidi algorithm. A caret inside a right-to-left word is placed as if the word ran left to right. A left-to-right paragraph still lays out a Hebrew phrase's words left to right.
- **A right-to-left word wider than its line**, as in a narrow table cell, runs past the line's end instead of breaking. Cutting it needs the word shaped again in two pieces; GPUI's own cut assumes glyphs in byte order and crashed.
- **Frames that are not drop caps** (`w:framePr` with a position) draw as normal paragraphs. They are positioned objects, like lane Q's text boxes.
- **Underline position and thickness** are fixed fractions of the size, not each font's own; Calibri, Times New Roman and Arial all sit within a hundredth of an em of them.
- **Emboss and engrave colors** follow LibreOffice; Word's own PDFs will say whether Word differs.
- **A drop cap's letter** is drawn at the size the file gives it. LibreOffice instead grows the letter to fill its lines, so in corpus file 36, which sets a smaller size than that, Markie's letters are shorter than LibreOffice's. Word's own PDFs will say which Word does.

On the Mac too: the Word view is the same code, so every fix above draws on the Mac as on the iPad. Beyond Word files, one thing changed: right-to-left text in RTF and ODT files is also shaped a word at a time, which fixes the same garbling there.

Electron and Caladea: Electron on `main` loads the same files, `src/assets/fonts/caladea/Caladea-*.woff2`. Its records still pin 1.001 and the OFL, and its font build would put 1.001 back, so the PR that merges this branch into `main` has four steps to take. They are under Fonts, in "Caladea 1.002 on main".

#### Before and after, lane R

Each picture is LibreOffice with Word's fonts on the left, Markie before lane R in the middle and Markie after on the right, drawn on the iPad simulator at 75%. Before is `rust/ipad` with lane M's view speed work. LibreOffice stands in for Word, and differs from it here in two ways: it draws no bar tabs, and it grows a drop cap's letter to fill its lines. The pictures were taken before lane Q's files took numbers 25 to 30, so the label inside each picture shows its file's old number, six lower.

Cambria's stand-in, Caladea 1.002 (R1). The body text now wraps at the same words as LibreOffice's Cambria:

![01a-styles-word2010](word-fidelity/phase2-r/01a-styles-word2010.png)

The file's own colors on Light Paper, with spacing, scale, underlines and effects (R2 to R5). The 40% lighter accent is no longer darkened:

![04-run-looks](word-fidelity/phase2-r/04-run-looks.png)

Character spacing, scale and kerning (R3):

![31-character-spacing](word-fidelity/phase2-r/31-character-spacing.png)

Underline kinds and colors, outline, shadow, emboss and engrave (R4, R5):

![32-underlines-effects](word-fidelity/phase2-r/32-underlines-effects.png)

Tables in table cells (R6):

![33-nested-tables](word-fidelity/phase2-r/33-nested-tables.png)

Footnote and endnote marks, with the notes at the end of the sheet (R7). LibreOffice puts the footnotes at the foot of its page, below this picture:

![34-footnotes-endnotes](word-fidelity/phase2-r/34-footnotes-endnotes.png)

Drop caps (R9). Markie draws the letter at the file's size:

![36-drop-caps](word-fidelity/phase2-r/36-drop-caps.png)

Bar tabs and right-to-left paragraphs (R10). The before app crashed on this file:

![37-bar-tabs-rtl](word-fidelity/phase2-r/37-bar-tabs-rtl.png)

## Open gaps, ranked

Ranked by how often it is hit, how bad it looks, and the cost. Ranks 4, 5 (marks and end notes), 8 to 12, 15 and 17 are fixed in phase 2, lane R, and kept here for their numbers. Severity: 3 means content is missing or wrong, 2 means the page reads differently, 1 means a detail. Estimates are agent time, one agent unless noted.

| Rank | Gap | Word | Markie now | Hits | Severity | Files a fix touches | Estimate |
|---|---|---|---|---|---|---|---|
| 1 | Real pages | Text flows onto pages of the section's size, with widow and orphan control, keep with next and a table's header row repeated | One long sheet. A page break is a dashed rule | Every multi-page file | 3 | `markie-office-view/src/layout.rs` (paginate), `view.rs` `render_sheet` and the frame loop | 6 to 8 h, after lane M merges |
| 2 | Headers and footers | Default, first-page and even-page headers and footers, with page numbers | Not drawn | Most | 3 | `markie-office/src/docx/parts.rs` and a new `docx/pages.rs`, `model.rs`, page chrome in `view.rs` | 4 to 6 h, after rank 1 |
| 3 | Text boxes, shapes and cover pages | A box at its anchor, with fill, outline and its own paragraphs | The box's text runs on inline at the start of the paragraph that holds it, with no breaks between its paragraphs. Shapes not drawn | Occasional, and every cover page | 3 | `docx/mod.rs` (give the box's paragraphs their own blocks), a new `docx/drawing.rs`, a new `view_float.rs` | 4 to 6 h to draw boxes and shapes at their anchor |
| 4 | Nested tables | A table inside a cell | The inner table is not drawn | Occasional: forms, resumes | 3 | `model.rs` cell blocks, `view_word.rs` | 2 to 4 h |
| 5 | Footnote and endnote marks | A raised number in the text, notes at the page foot or the end | Neither the mark nor the note is drawn | Common in reports and legal text | 3 | `docx/parts.rs` (`footnotes.xml`), `display.rs`, `view.rs` | 2 h for marks and notes at the end of the sheet; page-foot notes come with rank 1 |
| 6 | Floating pictures and text wrap | A picture at its anchor, text wrapping around it | Drawn inline, read-only, no wrap. A picture behind the text is left out, since inline it would push the text down | Occasional | 2 | `docx/media.rs`, `view_float.rs`, `flow.rs` (wrap exclusions) | 4 h at the anchor; 1 day with square wrap |
| 7 | Columns and sections | Two or three columns; a landscape page inside a portrait file | One column, and the whole file takes the last section's page size, so a portrait file that ends on a landscape page is drawn landscape | Occasional | 2 | `layout.rs`, `docx/pages.rs` | 4 to 6 h, after rank 1 |
| 8 | Small inline pictures | A logo or signature sits on the text's baseline | It breaks the line and sits above the text | Common | 2 | `flow.rs` (inline objects), `view.rs` picture element | 3 to 4 h |
| 9 | The picture frame | No frame or margin | Electron's picture button: a 1 px border and 10 px margins | Common | 1 | `view.rs` picture element | 1 h |
| 10 | Cambria's stand-in | Cambria | Caladea 1.001, 4.5% narrower, so Word 2007 to 2010 headings wrap early | Occasional | 1 | `src/assets/fonts`, `markie-core/src/fonts` | 1 h, Kirby's call |
| 11 | Character spacing and scale | `w:spacing`, `w:kern`, `w:w` | Ignored. Word 2013's Title style tightens by half a point | Common in titles | 1 | `display.rs`, `flow.rs` | 2 h |
| 12 | Underline styles and text effects | Double, thick, dotted, dashed, wavy, words only, an underline color; outline and emboss | One thin line in the text color; outline and emboss drawn as plain text | Occasional | 1 | `display.rs`, `view.rs` `text_runs` | 1 to 2 h |
| 13 | Watermarks | A large faint word behind each page | Not drawn | Occasional | 2 | With ranks 2 and 3 | 1 h after them |
| 14 | Charts, SmartArt and equations | Drawn | Not drawn | Occasional | 3 | `docx/drawing.rs`; equations need an OMML renderer | Charts and SmartArt: 2 h for a fallback picture where the file has one. Equations: days; the Markdown math renderer is a start |
| 15 | Drop caps and frames | `w:framePr` | A normal paragraph | Rare | 1 | `display.rs`, `view.rs` | 3 h |
| 16 | Page borders and page color | Drawn | Not drawn | Rare | 1 | With rank 1 | 1 h |
| 17 | Bar tabs, right-to-left paragraphs | Drawn | Bar tabs skipped; right-to-left untested | Rare in English | 1 | `flow.rs` | 2 h |

## Phase 2 lanes

Three lanes with separate files. Lanes R and Q can start now. Lane P starts when lane M (ENG-9512) is merged into `rust/markie-rs`.

| Lane | Gaps | Files it owns | Agent time |
|---|---|---|---|
| P, pages | Ranks 1, 2, 7, 13 and 16; page-foot footnotes from rank 5 | `layout.rs`, `view.rs` page code, a new `view_page.rs`, `docx/parts.rs`, a new `docx/pages.rs` | About a day: pages, then headers and footers, then columns and sections. Serial, since each builds on the page model. Blocked on lane M |
| Q, floating objects | Ranks 3, 6 (at the anchor), 9 and 14 (fallback pictures) | `docx/media.rs`, a new `docx/drawing.rs`, a new `view_float.rs`, block building in `docx/mod.rs` | Half a day to a day. Square wrap needs `flow.rs`, so it follows lane R |
| R, text and fonts | Ranks 4, 5 (marks and end notes), 8, 10, 11, 12, 15 and 17 | `flow.rs`, `view_word.rs`, `display.rs` run reader, `view.rs` `text_runs`, `markie-core/src/fonts` | Half a day to a day, in parallel with Q |

Waits for all three: a Kirby check against Word's own PDFs of the corpus (see [What we need from Kirby](#what-we-need-from-kirby)), and lane M's merge for lane P.

## Fonts

Markie can't ship Microsoft's fonts. Measured on this Mac against Word's own copies, read in place.

### How Markie bundles fonts today

- `src/assets/fonts` holds 54 woff2 files, 3.27 MB, cut to Latin and Latin Extended, with their licenses.
- Six families stand in for Microsoft fonts, 1.10 MB in all: Carlito (Calibri), Caladea (Cambria), Arimo (Arial), Tinos (Times New Roman), Cousine (Courier New) and Gelasio (Georgia).
- `office_native_family` in `rust/crates/markie-core/src/fonts/mod.rs` picks, in order: the document's embedded copy, the real font by name, the bundled stand-in when the real font is missing, then the name.
- Phase 1 added screen-only stand-ins for names that had none: Aptos to Source Sans 3, Calibri Light to Carlito. Both already ship, so no bytes were added.

### Options

| Word font | Used by | Option | Width against Word | License | App size |
|---|---|---|---|---|---|
| Calibri | Body of Word 2007 to 2022 | Carlito 1.104, bundled | Exact: 1,154 of 1,156 code points match | OFL-1.1 | 0 (270 KB today) |
| Calibri Light | Headings of Word 2013 to 2022 | Carlito Regular | 1.2% wider, heavier strokes | OFL-1.1 | 0 |
| Cambria | Headings of Word 2007 to 2010 | Caladea 1.001, bundled until phase 2 | 4.5% narrower: not metric-compatible | OFL-1.1 | 73 KB |
| Cambria | | **Caladea 1.002, ChromeOS 2013 build, bundled in phase 2** | Exact on Basic Latin; 27 of 416 rare symbols differ | Apache-2.0 | 64 KB subset, replacing 73 KB |
| Aptos | Body of Word 2023 on | **Source Sans 3, bundled** | 2.6% narrower; same a, g, t and y; x-height 1.02x | OFL-1.1 | 0 |
| Aptos | | Inter Tight | 0.1% narrower, but x-height 1.15x reads bigger | OFL-1.1 | +257 KB |
| Aptos | | Selawik | 3.3% wider, no italics | OFL-1.1 | +26 KB |
| Arial, Times New Roman, Courier New | | Arimo, Tinos, Cousine, bundled | Exact | OFL-1.1 | 0 |
| Arial, Times New Roman, Courier New | | Liberation 2.1.5 | Exact, same as the bundled three | OFL-1.1 | +207 to 258 KB each, no gain |
| Any | | Fonts already on the system | Mac and iPad have Arial, Times New Roman, Courier New and Georgia, the real fonts. Neither has Aptos, Calibri or Cambria, or a close substitute: the nearest is Charter, 3.3% wider than Cambria | Apple | 0 |

### Recommendation

1. **Swap Caladea 1.001 for the ChromeOS Caladea 1.002.** Done in phase 2 (R1), on Kirby's call. Cambria headings stop wrapping early, and the files are 9 KB smaller. The Apache-2.0 text ships beside them, as it does for Roboto Slab.
2. Keep Carlito for Calibri and Calibri Light.
3. Keep Source Sans 3 for Aptos. Drawing it at 1.027x the run size would match Aptos's width on average; try it only after a check against a Word PDF.
4. Add nothing for Arial, Times New Roman, Courier New or Georgia.

The line height rule (F2) is keyed by the name in the file, not the stand-in, because Arimo, Gelasio and Caladea carry vertical metrics far from the fonts they replace.

### Caladea 1.002 on main

This branch replaces the four files in `src/assets/fonts/caladea/` and their `LICENSE.txt`, which Electron on `main` loads too. Do not run `scripts/fonts/build-fonts.py` on `main` to catch up: it reads `scripts/fonts/sources.json`, which points Caladea at `ofl/caladea` in google/fonts, and would put 1.001 and the OFL text back. The PR that merges this branch into `main` must:

1. In `src/lib/fonts/bundled-files.generated.ts`, give Caladea's entry license `Apache-2.0`, version `1.002`, the ChromiumOS source (the archive address in `src/assets/fonts/caladea/LICENSE.txt` and `rust/scripts/word-fidelity/build-caladea.py`), and each file's size and SHA-256 from `rust/crates/markie-core/data/fonts.json`.
2. Take Caladea out of `scripts/fonts/sources.json` and `scripts/fonts/build-fonts.py`, or have `build-fonts.py` hand it to `build-caladea.py`.
3. In `src/lib/fonts/registry.test.ts`, allow this one source. The checks at lines 89 to 92 (each file's size and SHA-256) and 111 to 113 (the OFL text) pass once step 1 records the new files and Apache-2.0. The check at lines 120 to 126 wants every source in google/fonts, and an Apache-2.0 one under `apache/`, so it needs an exception for Caladea.
4. In `docs/FONTS.md`, make the Caladea row Apache-2.0, version 1.002, 62 KB as that table counts.

### iPad and Mac fonts

| Family | Mac | iPad |
|---|---|---|
| Arial, Courier New, Georgia, Times New Roman, Verdana, Trebuchet MS, Helvetica, Charter, Palatino, Gill Sans | Yes | Yes |
| Tahoma, Comic Sans MS, Arial Black, Arial Narrow, Lucida Grande | Yes | No: they fall back to the system sans on iPad |
| Carlito | No | On disk but hidden from the font list, so Markie bundles its own |
| Aptos, Calibri, Cambria, Segoe UI, Consolas, Century Gothic, Garamond | No | No |

## What we need from Kirby

- **A short session to save Word's own PDFs of the corpus.** Open each file in `rust/crates/markie-office/tests/fixtures/word-fidelity` in Word and save it as PDF into one folder. That replaces LibreOffice as the reference and checks the Aptos line height (win or typo metrics), table autofit and Word 2023 kerning. About 15 minutes for 35 files.
- **Lane P's start:** it waits on lane M's merge.

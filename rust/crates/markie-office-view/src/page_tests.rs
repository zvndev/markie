//! Page view's real pages (ENG-9525), headless with real text shaping: the
//! corpus's page files break where LibreOffice breaks them, each page shows
//! the header and footer Word picks with its page numbers, and a paragraph
//! split across pages answers clicks and draws the caret in the copy that
//! shows the text. A child of `view`, so it reaches the view's own state.

use gpui_kit::*;
use markie_office::model::{Block, Format, NoteKind, TextPosition, Watermark};

use super::Painted;
use super::frame_tests::{docx, docx_with_notes, draw, open_format, open_view, table_body, test_app};
use super::page::{field_text, page_story, page_watermark, shown_story};
use crate::view::{ViewMode, WordView};

type Window = TestAppWindow<WordView>;

fn corpus(name: &str) -> Vec<u8> {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../markie-office/tests/fixtures/word-fidelity");
    std::fs::read(folder.join(name)).unwrap()
}

fn settle(app: &mut TestApp, window: &mut Window) {
    for _ in 0..200 {
        draw(app, window);
        if window.read(|v, _| v.sheet.slots.iter().all(|s| s.height.is_some())) {
            break;
        }
    }
    draw(app, window);
    draw(app, window);
}

fn open_pages(app: &mut TestApp, name: &str) -> Window {
    let mut window = open_view(app, &corpus(name), size(px(1180.), px(820.)));
    window.update(|v, _, _| {
        v.mode = ViewMode::Page;
        v.set_zoom(1.0);
    });
    settle(app, &mut window);
    window
}

/// Each page's header and footer text, as the page shows it.
fn stories(window: &Window) -> Vec<(String, String)> {
    window.read(|v, _| {
        let doc = v.editor.rich();
        let plan = v.page.plan.clone();
        plan.pages
            .iter()
            .map(|page| {
                let text = |footer: bool| {
                    let Some(story) = page_story(doc, page, footer).and_then(|i| doc.pages.stories.get(i)) else { return String::new() };
                    let shown = shown_story(story, &|field| field_text(doc, &plan, page, field));
                    let mut out = Vec::new();
                    for block in &story.blocks {
                        match block {
                            Block::Paragraph(id) => out.push(shown[id].text.clone()),
                            Block::Table(id) => {
                                let table = story.tables.iter().find(|t| &t.id == id).unwrap();
                                for pid in table.rows.iter().flat_map(|r| &r.cells).flat_map(|c| &c.paragraph_ids) {
                                    out.push(shown[pid].text.clone());
                                }
                            }
                        }
                    }
                    out.into_iter().filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join(" | ")
                };
                (text(false), text(true))
            })
            .collect()
    })
}

#[::core::prelude::v1::test]
fn the_page_files_break_into_as_many_pages_as_libreoffice_draws() {
    // LibreOffice 25 draws 7, 6, 3 and 2 pages. Carlito stands in for Calibri width for width.
    for (name, pages) in [("40-pages-keep-rules.docx", 7), ("41-headers-odd-even.docx", 6), ("42-landscape-columns.docx", 3), ("43-watermark-border-color.docx", 2)] {
        let mut app = test_app();
        let window = open_pages(&mut app, name);
        let count = window.read(|v, _| v.page.plan.pages.len());
        assert_eq!(count, pages, "{name}");
    }
}

#[::core::prelude::v1::test]
fn a_landscape_section_gets_its_own_page_and_columns_fill_in_turn() {
    let mut app = test_app();
    let window = open_pages(&mut app, "42-landscape-columns.docx");
    window.read(|v, _| {
        let plan = &v.page.plan;
        let shapes: Vec<(usize, bool)> = plan.pages.iter().map(|p| (p.section, v.page.papers[p.section].width > v.page.papers[p.section].height)).collect();
        assert_eq!(shapes, [(0, false), (1, true), (2, false)]);
        // The last page holds the third section's text, then the three columns below it.
        let last = plan.pages.last().unwrap();
        assert_eq!(last.regions.len(), 2);
        assert_eq!(last.regions[1].columns.len(), 3);
        assert!(last.regions[1].columns.iter().all(|c| !c.is_empty()), "every column has text: {:?}", last.regions[1].columns);
    });
}

#[::core::prelude::v1::test]
fn each_page_shows_the_header_and_footer_word_picks_with_its_numbers() {
    let mut app = test_app();
    let window = open_pages(&mut app, "41-headers-odd-even.docx");
    let got = stories(&window);
    let want = [
        // A title page: its own header and no footer.
        ("Harbor Lane Cooperative", ""),
        ("Even page\t\tHarbor Lane Cooperative", "Page 2"),
        ("Annual report 2026\t\tOdd page", "Page 3 of 6"),
        ("Even page\t\tHarbor Lane Cooperative", "Page 4"),
        // The appendix restarts at i in lower-case roman numerals, with its own header table.
        ("HLC | Appendix | December 2026", "Appendix page i of ii"),
        // Its even page keeps the even header and footer of the section before.
        ("Even page\t\tHarbor Lane Cooperative", "Page ii"),
    ];
    let want: Vec<(String, String)> = want.iter().map(|(h, f)| (h.to_string(), f.to_string())).collect();
    assert_eq!(got, want);
}

#[::core::prelude::v1::test]
fn a_click_and_the_caret_land_in_the_copy_of_a_split_paragraph_that_shows_them() {
    let mut app = test_app();
    let mut window = open_pages(&mut app, "40-pages-keep-rules.docx");
    // A paragraph whose text runs from one page onto the next.
    let (block, page, top) = window.read(|v, _| {
        let plan = &v.page.plan;
        let (p, piece) = plan
            .pages
            .iter()
            .enumerate()
            .flat_map(|(p, page)| page.pieces().map(move |x| (p, x.clone())))
            .find(|(_, x)| x.from > 0.0 && matches!(v.editor.rich().blocks[x.block], Block::Paragraph(_)))
            .expect("a paragraph split across pages");
        (piece.block, p, v.page.tops[p])
    });
    // The break between the two pages in the middle of the view.
    window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-(top - 300.0)))));
    draw(&mut app, &window);
    draw(&mut app, &window);
    let id = window.read(|v, _| match &v.editor.rich().blocks[block] {
        Block::Paragraph(id) => id.clone(),
        Block::Table(_) => unreachable!(),
    });
    let copies = window.read(|v, _| v.painted.borrow().get(&id).map(|p| p.visible().map(|(_, b)| b).collect::<Vec<_>>()).unwrap_or_default());
    assert_eq!(copies.len(), 2, "both slices on screen, page {page}: {copies:?}");
    let (above, below) = (copies[0], copies[1]);
    assert!(above.bottom() < below.top(), "the slices are a page apart: {above:?} {below:?}");
    // A click on the second slice finds text after the first slice's.
    let hit = |w: &Window, at: Point<Pixels>| w.read(|v, _| v.hit(at)).unwrap();
    let first = hit(&window, point(above.left() + px(5.), above.top() + px(5.)));
    let second = hit(&window, point(below.left() + px(5.), below.top() + px(5.)));
    assert_eq!((first.paragraph_id.as_str(), second.paragraph_id.as_str()), (id.as_str(), id.as_str()));
    assert!(second.offset > first.offset, "{first:?} {second:?}");
    // The caret there is drawn in the second slice, not in the first slice's clipped-away copy.
    window.update(|v, _, _| v.editor.set_caret(TextPosition { paragraph_id: id.clone(), offset: second.offset }, false));
    draw(&mut app, &window);
    let (caret, height) = window.read(|v, _| v.caret_window_point()).unwrap();
    assert!(caret.y >= below.top() - px(1.) && caret.y + height <= below.bottom() + px(1.), "caret {caret:?} in {below:?}");
}

/// Lane Q's cover page (ENG-9523) on real pages: every cover object sits on
/// the first page, the tab placed against the second page is measured from
/// that page's corner, and the text after the cover's break starts the next
/// page at its top margin, with no room kept for the cover above it.
#[::core::prelude::v1::test]
fn a_cover_page_keeps_its_objects_on_its_own_page_and_the_text_after_it_starts_the_next() {
    let mut app = test_app();
    let window = open_pages(&mut app, "27-cover-page.docx");
    window.read(|v, _| {
        let plan = v.page.plan.clone();
        let tops = &v.page.tops;
        let paper = &v.page.papers[0];
        assert_eq!((plan.page_of[0], plan.page_of[2]), (0, 1), "the cover, then the text after its break on the next page");
        let first = plan.pages[1].regions[0].columns[0].first().unwrap();
        assert_eq!((first.block, plan.pages[1].regions[0].top + first.y), (2, 0.0), "the text starts at the second page's top margin");
        let floats = &v.sheet.floats;
        assert_eq!(floats.placed.len(), 8);
        for placed in floats.placed.iter().filter(|p| p.index < 7) {
            assert!(placed.y >= tops[0] && placed.y + placed.h <= tops[0] + paper.height + 0.5, "cover object {} on the first page: {placed:?}", placed.index);
        }
        let tab = floats.placed.iter().find(|p| p.index == 7).unwrap();
        assert!((tab.y - (tops[1] + 28.8 * crate::layout::PX_PER_POINT)).abs() < 0.5, "the tab 0.4 in below the second page's top: {} from {}", tab.y, tops[1]);
        // Pages replace the room explicit breaks keep in Continuous view.
        assert_eq!(floats.extra, floats.reserve);
        assert_eq!(floats.extra[1], 0.0, "the break-only paragraph keeps no room");
    });
}

/// Lane R's footnotes (ENG-9524) on real pages: each sits at the foot of the
/// page that holds its mark, below the body's text and above the bottom
/// margin, and is drawn there; the endnotes follow the body at the end.
#[::core::prelude::v1::test]
fn footnotes_sit_at_the_foot_of_their_marks_page_and_endnotes_follow_the_body() {
    let mut app = test_app();
    let mut window = open_pages(&mut app, "34-footnotes-endnotes.docx");
    // The foot of the first page in the middle of the view.
    let bottom = window.read(|v, _| v.page.tops[0] + v.page.papers[0].height);
    window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-(bottom - 500.0)))));
    draw(&mut app, &window);
    draw(&mut app, &window);
    window.read(|v, _| {
        let doc = v.editor.rich();
        let plan = &v.page.plan;
        let sheet = v.page.seen.borrow().sheet.expect("the sheet was drawn");
        let mut footnotes = 0;
        for note in &doc.notes {
            let block = v.sheet.block_of[&note.paragraph_ids[0]];
            let p = plan.page_of[block];
            let page = &plan.pages[p];
            let paper = &v.page.papers[page.section];
            match note.kind {
                NoteKind::Footnote => {
                    footnotes += 1;
                    let mark = v.sheet.block_of[&note.reference.as_ref().expect("a mark in the body").paragraph_id];
                    assert!(page.pieces().any(|x| x.block == mark), "footnote {} on its mark's page {p}", note.mark);
                    assert!(page.notes.iter().any(|n| n.0 == block));
                    let top = v.page.sheet_y(block, 0.0).unwrap();
                    let body = v.page.tops[p] + paper.top + page.regions.iter().map(|r| r.top + r.height).fold(0.0, f32::max);
                    let margin = v.page.tops[p] + paper.height - paper.bottom;
                    assert!(top >= body && top < margin, "footnote {} at {top}, the body ends at {body}, the margin at {margin}", note.mark);
                    let drawn = v.painted.borrow().get(&note.paragraph_ids[0]).and_then(|x| x.visible().next().map(|(_, b)| f32::from(b.top()) - sheet));
                    let drawn = drawn.expect("the footnote is drawn");
                    assert!(drawn >= top - 1.0 && drawn < margin, "footnote {} drawn at {drawn}, planned at {top}", note.mark);
                }
                NoteKind::Endnote => assert!(page.pieces().any(|x| x.block == block), "endnote {} after the body", note.mark),
            }
        }
        assert_eq!(footnotes, 3);
    });
}

fn open_bytes(app: &mut TestApp, format: Format, bytes: &[u8]) -> Window {
    let mut window = open_format(app, format, bytes, size(px(1180.), px(820.)));
    window.update(|v, _, _| {
        v.mode = ViewMode::Page;
        v.set_zoom(1.0);
    });
    settle(app, &mut window);
    window
}

/// Keys pressed in the view, and the frames after them.
fn press(app: &mut TestApp, window: &mut Window, keys: &str) {
    window.update(|v, window, cx| v.focus.focus(window, cx));
    window.simulate_keystrokes(keys);
    draw(app, window);
    draw(app, window);
}

fn paragraph_id(v: &WordView, block: usize) -> Option<String> {
    match &v.editor.rich().blocks[block] {
        Block::Paragraph(id) => Some(id.clone()),
        Block::Table(_) => None,
    }
}

/// The caret's line in its paragraph, as last frame drew it, and whether a copy shows it.
fn caret_line(window: &Window) -> (String, usize, bool) {
    window.read(|v, _| {
        let focus = &v.editor.focus;
        let painted = v.painted.borrow();
        let copies = painted.get(&focus.paragraph_id).expect("the caret's paragraph is drawn");
        (focus.paragraph_id.clone(), copies.line_of(focus.offset).unwrap().0, copies.shown_caret(focus.offset).is_some())
    })
}

/// Review finding 1: at a page's last line the point a line below lands in
/// the margin, nearest the caret's own line. Down then went to the end of
/// the document and up to its start; they step to the next or previous line.
#[::core::prelude::v1::test]
fn up_and_down_step_across_a_page_break_to_the_next_line_not_the_documents_edge() {
    let mut app = test_app();
    let mut window = open_pages(&mut app, "40-pages-keep-rules.docx");
    // A break between two paragraphs, and one inside a paragraph.
    let (between, inside) = window.read(|v, _| {
        let plan = &v.page.plan;
        let (mut between, mut inside) = (None, None);
        for p in 0..plan.pages.len() - 1 {
            let (Some(last), Some(next)) = (plan.pages[p].pieces().last(), plan.pages[p + 1].pieces().next()) else { continue };
            match (paragraph_id(v, last.block), paragraph_id(v, next.block)) {
                (Some(a), Some(_)) if last.block == next.block => drop(inside.get_or_insert((p, a))),
                (Some(a), Some(b)) => drop(between.get_or_insert((p, a, b))),
                _ => {}
            }
        }
        (between.expect("a page ending with a whole paragraph"), inside.expect("a paragraph split across pages"))
    });
    let show_break = |app: &mut TestApp, window: &mut Window, p: usize| {
        let top = window.read(|v, _| v.page.tops[p + 1]);
        window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-(top - 400.0)))));
        draw(app, window);
        draw(app, window);
    };

    // Between paragraphs: from the end of page p's last one to the first line of the next.
    let (p, above, below) = between;
    show_break(&mut app, &mut window, p);
    let end = window.read(|v, _| v.editor.shown(v.editor.paragraph(&above).unwrap()).0.len());
    window.update(|v, _, _| v.editor.set_caret(TextPosition { paragraph_id: above.clone(), offset: end }, false));
    draw(&mut app, &window);
    let lines = window.read(|v, _| v.painted.borrow()[&above].line_of(end).unwrap());
    press(&mut app, &mut window, "down");
    assert_eq!(caret_line(&window), (below.clone(), 0, true), "down from page {p}'s last line");
    press(&mut app, &mut window, "up");
    assert_eq!(caret_line(&window), (above.clone(), lines.0, true), "up from page {}'s first line", p + 1);

    // Inside a paragraph: from its last line on one page to its first on the next.
    let (p, id) = inside;
    show_break(&mut app, &mut window, p);
    let (last, offset) = window.read(|v, _| {
        let painted = v.painted.borrow();
        let copies = &painted[&id];
        let (layout, clip) = &copies.copies[0];
        let lines = layout.line_of(0).unwrap().1;
        let last = (0..lines).rev().find(|&n| layout.line_middle(n).is_some_and(|y| Painted::shows(clip, y))).expect("a line on the first page");
        (last, copies.index_on_line(last, layout.bounds().left() + px(20.), None).unwrap())
    });
    window.update(|v, _, _| v.editor.set_caret(TextPosition { paragraph_id: id.clone(), offset }, false));
    draw(&mut app, &window);
    press(&mut app, &mut window, "down");
    assert_eq!(caret_line(&window), (id.clone(), last + 1, true), "down across the break inside the paragraph");
    let second = window.read(|v, _| v.caret_window_point().unwrap().0.y);
    let first_copy_bottom = window.read(|v, _| v.painted.borrow()[&id].visible().next().unwrap().1.bottom());
    assert!(second > first_copy_bottom, "the caret moved to the next page's copy: {second:?} below {first_copy_bottom:?}");
    press(&mut app, &mut window, "up");
    assert_eq!(caret_line(&window), (id.clone(), last, true), "up across the break inside the paragraph");

    // Command-down and command-up still go to the document's end and start.
    press(&mut app, &mut window, "cmd-down");
    let (focus, end) = window.read(|v, _| {
        let last = v.editor.doc().paragraphs.last().unwrap();
        (v.editor.focus.clone(), TextPosition { paragraph_id: last.id.clone(), offset: v.editor.shown(last).0.len() })
    });
    assert_eq!(focus, end);
    press(&mut app, &mut window, "cmd-up");
    let (focus, start) = window.read(|v, _| (v.editor.focus.clone(), TextPosition { paragraph_id: v.editor.doc().paragraphs[0].id.clone(), offset: 0 }));
    assert_eq!(focus, start);
}

/// Up from the first line under a page's header looks into the header,
/// and down from the last line over its footer into the footer: they step
/// to the line before or after in the text, on every page of the headers file.
#[::core::prelude::v1::test]
fn up_and_down_step_past_headers_and_footers() {
    let mut app = test_app();
    let mut window = open_pages(&mut app, "41-headers-odd-even.docx");
    let breaks = window.read(|v, _| {
        let plan = &v.page.plan;
        (0..plan.pages.len() - 1)
            .filter_map(|p| {
                let (last, next) = (plan.pages[p].pieces().last()?, plan.pages[p + 1].pieces().next()?);
                (last.block != next.block).then_some(())?;
                Some((p, paragraph_id(v, last.block)?, paragraph_id(v, next.block)?))
            })
            .collect::<Vec<_>>()
    });
    assert!(breaks.len() >= 2, "{breaks:?}");
    for (p, above, below) in breaks {
        let top = window.read(|v, _| v.page.tops[p + 1]);
        window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-(top - 400.0)))));
        draw(&mut app, &window);
        draw(&mut app, &window);
        window.update(|v, _, _| v.editor.set_caret(TextPosition { paragraph_id: below.clone(), offset: 0 }, false));
        draw(&mut app, &window);
        press(&mut app, &mut window, "up");
        let focus = window.read(|v, _| v.editor.focus.paragraph_id.clone());
        assert_eq!(focus, above, "up from page {}'s first line", p + 1);
        press(&mut app, &mut window, "down");
        let focus = window.read(|v, _| v.editor.focus.paragraph_id.clone());
        assert_eq!(focus, below, "down from page {p}'s last line");
    }
}

/// Review finding 2: a row taller than the page was placed whole and clipped
/// to the page, losing most of it. It breaks across pages, and all of it shows.
#[::core::prelude::v1::test]
fn a_table_row_taller_than_a_page_breaks_across_pages_and_all_of_it_shows() {
    let mut app = test_app();
    let mut window = open_bytes(&mut app, Format::Docx, &docx(&table_body(1, 1, 120), ""));
    let (pieces, body) = window.read(|v, _| {
        let plan = &v.page.plan;
        let pieces: Vec<(usize, f32, f32)> = plan.pages.iter().enumerate().flat_map(|(p, page)| page.pieces().filter(|x| x.block == 0).map(move |x| (p, x.from, x.to))).collect();
        (pieces, v.page.geometry[0].body)
    });
    assert!(pieces.len() >= 3, "the row runs over three pages: {pieces:?}");
    for (k, &(p, from, to)) in pieces.iter().enumerate() {
        assert_eq!(p, k, "one slice a page: {pieces:?}");
        assert!(to - from <= body + 0.5, "slice {k} fits the {body} px body: {pieces:?}");
        if k > 0 {
            assert_eq!(from, pieces[k - 1].2, "the slices meet: {pieces:?}");
        }
    }
    // Every line of the cell is drawn on its page, the last one on the last page.
    let (last_page, last) = window.read(|v, _| {
        let table = &v.editor.rich().tables[0];
        (pieces.last().unwrap().0, table.rows[0].cells[0].paragraph_ids.last().unwrap().clone())
    });
    let top = window.read(|v, _| v.page.tops[last_page]);
    window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-(top - 100.0)))));
    draw(&mut app, &window);
    draw(&mut app, &window);
    let shown = window.read(|v, _| v.painted.borrow().get(&last).and_then(|p| p.shown_caret(0)));
    assert!(shown.is_some(), "the cell's last line shows on page {last_page}");
}

/// Review finding 3: outside DOCX a paragraph pads only the space before it
/// that the one above leaves, but the page dropped all of it, so the first
/// line of a page after a natural break sat above its clip.
#[::core::prelude::v1::test]
fn in_rtf_the_first_line_of_a_page_after_a_natural_break_shows() {
    let mut rtf = String::from(r"{\rtf1\ansi\deff0{\fonttbl{\f0\fswiss Helvetica;}}\f0\fs24 ");
    for k in 0..80 {
        rtf.push_str(&format!(r"\pard\sb240\sa240 Paragraph {k} of a document with room above and below each paragraph.\par "));
    }
    rtf.push('}');
    let mut app = test_app();
    let mut window = open_bytes(&mut app, Format::Rtf, rtf.as_bytes());
    let (pages, id, top) = window.read(|v, _| {
        let first = v.page.plan.pages[1].pieces().next().unwrap().block;
        (v.page.plan.pages.len(), paragraph_id(v, first).unwrap(), v.page.tops[1])
    });
    assert!(pages >= 3, "{pages} pages");
    window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-(top - 100.0)))));
    draw(&mut app, &window);
    draw(&mut app, &window);
    let shown = window.read(|v, _| v.painted.borrow().get(&id).and_then(|p| p.shown_caret(0)));
    assert!(shown.is_some(), "the second page's first line shows");
}

/// Review finding 4: in columns of unequal width each copy wrapped at its
/// own column's width while the breaks came from another's, so a slice
/// skipped, repeated or blanked text. Every copy wraps at one width.
#[::core::prelude::v1::test]
fn in_columns_of_unequal_width_every_copy_has_the_lines_its_breaks_came_from() {
    let sentence = "Columns of unequal width keep the same lines in every copy of a paragraph split between them.";
    let body: String = (0..14).map(|k| format!("<w:p><w:r><w:t>{k}. {}</w:t></w:r></w:p>", [sentence; 4].join(" "))).collect();
    // Two inches, then four.
    let columns = r#"<w:cols w:num="2" w:space="720" w:equalWidth="0"><w:col w:w="2880" w:space="720"/><w:col w:w="5760"/></w:cols>"#;
    let mut app = test_app();
    let mut window = open_bytes(&mut app, Format::Docx, &docx(&body, columns));
    // A paragraph that runs from the first column into the second on one page.
    let (p, block, id) = window.read(|v, _| {
        let plan = &v.page.plan;
        plan.pages
            .iter()
            .enumerate()
            .find_map(|(p, page)| {
                let region = &page.regions[0];
                let (left, right) = (region.columns[0].last()?, region.columns.get(1)?.first()?);
                (left.block == right.block && plan.pages.iter().flat_map(|x| x.pieces()).filter(|x| x.block == left.block).count() == 2).then(|| (p, left.block, paragraph_id(v, left.block).unwrap()))
            })
            .expect("a paragraph split between the columns")
    });
    let top = window.read(|v, _| v.page.tops[p]);
    window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-(top - 20.0)))));
    draw(&mut app, &window);
    draw(&mut app, &window);
    window.read(|v, _| {
        let painted = v.painted.borrow();
        let copies = &painted[&id].copies;
        assert_eq!(copies.len(), 2, "one copy a column");
        let widths: Vec<Pixels> = copies.iter().map(|(l, _)| l.bounds().size.width).collect();
        assert_eq!(widths[0], widths[1], "both copies wrap at one width");
        let lines = copies[0].0.line_of(0).unwrap().1;
        assert_eq!(lines, v.sheet.slots[block].cuts.as_ref().unwrap().len(), "the copies have the lines the breaks came from");
        // Each line shows in one of the two copies.
        for n in 0..lines {
            let shown = copies.iter().filter(|(l, clip)| l.line_middle(n).is_some_and(|y| Painted::shows(clip, y))).count();
            assert_eq!(shown, 1, "line {n} of {lines} shows once");
        }
    });
}

/// The text layouts the last frame built, over every paragraph.
fn painted_copies(window: &Window) -> usize {
    window.read(|v, _| v.painted.borrow().values().map(|p| p.copies.len()).sum())
}

/// Review finding 5: a caret in a long table built every page the table
/// reaches, each laying out the whole table. The caret's page alone is
/// built, and each page lays out the rows it shows.
#[::core::prelude::v1::test]
fn a_caret_in_a_long_table_builds_its_own_page_and_each_page_lays_out_its_rows() {
    let mut app = test_app();
    let mut window = open_bytes(&mut app, Format::Docx, &docx(&table_body(1200, 3, 1), ""));
    let pages = window.read(|v, _| v.page.plan.pages.iter().filter(|p| p.pieces().any(|x| x.block == 0)).count());
    assert!(pages >= 20, "the table runs over {pages} pages");
    window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(0.))));
    draw(&mut app, &window);
    draw(&mut app, &window);
    let idle = painted_copies(&window);
    // The caret in row 600, with the view at the top.
    let id = window.read(|v, _| v.editor.rich().tables[0].rows[600].cells[0].paragraph_ids[0].clone());
    window.update(|v, _, _| v.editor.set_caret(TextPosition { paragraph_id: id.clone(), offset: 3 }, false));
    for _ in 0..3 {
        draw(&mut app, &window);
    }
    let with_caret = painted_copies(&window);
    assert!(idle < 3 * 120, "the view's pages lay out their rows alone: {idle} copies");
    assert!(with_caret < idle + 3 * 120, "the caret adds its own page alone: {with_caret} copies, {idle} without it");
    let shown = window.read(|v, _| v.focus_painted().and_then(|p| p.shown_caret(3)));
    assert!(shown.is_some(), "the caret's row is drawn on its page");
}

/// Review finding 8: the watermark came from any of the section's headers,
/// so a default header's showed on a title page with its own header.
#[::core::prelude::v1::test]
fn a_title_page_shows_its_own_headers_watermark_not_the_default_headers() {
    let mut app = test_app();
    let window = open_pages(&mut app, "41-headers-odd-even.docx");
    window.read(|v, _| {
        let plan = &v.page.plan;
        let mut doc = v.editor.rich().clone();
        assert!(doc.pages.sections[0].title_page && plan.pages[0].first);
        let default = doc.pages.sections[0].headers.default.expect("a default header");
        let mark = Watermark { text: "DRAFT".into(), font_family: None, color: None, opacity: 0.5, rotation: 315.0, width_points: 400.0, height_points: 100.0 };
        doc.pages.stories[default].watermark = Some(mark.clone());
        assert_eq!(page_watermark(&doc, &plan.pages[0]), None, "the title page's own header has none");
        assert_eq!(page_watermark(&doc, &plan.pages[2]), Some(mark), "page 3 shows the default header's");
    });
}

/// Review finding 9: Page view's scroll offset counts the pages' margins and
/// gaps, so keeping it on a switch to Continuous landed further down. The
/// text at the view's top holds.
#[::core::prelude::v1::test]
fn switching_from_pages_to_continuous_keeps_the_text_at_the_views_top() {
    let mut app = test_app();
    let mut window = open_pages(&mut app, "40-pages-keep-rules.docx");
    let top = window.read(|v, _| v.page.tops[4]);
    window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-(top + 300.0)))));
    draw(&mut app, &window);
    draw(&mut app, &window);
    let (block, share, below) = window.read(|v, _| v.page_switch_anchor()).expect("text at the view's top");
    window.update(|v, _, cx| {
        v.mode = ViewMode::Continuous;
        cx.notify();
    });
    settle(&mut app, &mut window);
    window.read(|v, _| {
        let view_top = -f32::from(v.scroll.offset().y) - v.content_top();
        let tops = crate::sheet::tops(&v.sheet.slots);
        let y = tops[block] + share * v.sheet.slots[block].size();
        assert!((y - below - view_top).abs() < 24.0, "block {block}'s point at {y}, {below} below the view's top at {view_top}");
    });
}

/// Down from the last line above a page's footnotes looks into them: it
/// steps to the next line of the body, on the next page, as in Word, and
/// up from there comes back. The footnotes are their own story.
#[::core::prelude::v1::test]
fn up_and_down_step_over_a_pages_footnotes_to_the_body() {
    let mut app = test_app();
    let sentence = "A body paragraph long enough to wrap over a few lines of the page, so pages break inside it now and then.";
    let body: String = (0..40)
        .map(|k| {
            let mark = if k == 2 { r#"<w:r><w:footnoteReference w:id="1"/></w:r>"# } else { "" };
            format!(r#"<w:p><w:r><w:t>{k}. {}</w:t></w:r>{mark}</w:p>"#, [sentence; 3].join(" "))
        })
        .collect();
    let mut window = open_bytes(&mut app, Format::Docx, &docx_with_notes(&body, "", &["A footnote at the foot of the first page."]));
    let (p, above, below) = window.read(|v, _| {
        let plan = &v.page.plan;
        (0..plan.pages.len() - 1)
            .find_map(|p| {
                (!plan.pages[p].notes.is_empty()).then_some(())?;
                let (last, next) = (plan.pages[p].pieces().last()?, plan.pages[p + 1].pieces().next()?);
                Some((p, paragraph_id(v, last.block)?, paragraph_id(v, next.block)?))
            })
            .expect("a page with footnotes followed by another")
    });
    let bottom = window.read(|v, _| v.page.tops[p + 1]);
    window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-(bottom - 400.0)))));
    draw(&mut app, &window);
    draw(&mut app, &window);
    // The last line on the page, in the copy that shows it.
    let offset = window.read(|v, _| {
        let painted = v.painted.borrow();
        let copies = &painted[&above];
        let (layout, clip) = &copies.copies[0];
        let lines = layout.line_of(0).unwrap().1;
        let last = (0..lines).rev().find(|&n| layout.line_middle(n).is_some_and(|y| Painted::shows(clip, y))).unwrap();
        copies.index_on_line(last, layout.bounds().left() + px(20.), None).unwrap()
    });
    window.update(|v, _, _| v.editor.set_caret(TextPosition { paragraph_id: above.clone(), offset }, false));
    draw(&mut app, &window);
    press(&mut app, &mut window, "down");
    let (focus, footnote) = window.read(|v, _| (v.editor.focus.paragraph_id.clone(), v.editor.story(&v.editor.focus.paragraph_id) == crate::editor::Story::Footnotes));
    assert!(!footnote, "down stays in the body: {focus}");
    assert_eq!(focus, below, "down from page {p}'s last line");
    press(&mut app, &mut window, "up");
    let focus = window.read(|v, _| v.editor.focus.clone());
    assert_eq!(focus.paragraph_id, above, "up from page {}'s first line", p + 1);
    // Where the point a line down lands on the footnote, it is not a line to step to.
    let note = window.read(|v, _| TextPosition { paragraph_id: v.editor.rich().notes[0].paragraph_ids[0].clone(), offset: 0 });
    assert!(window.read(|v, _| v.painted.borrow().contains_key(&note.paragraph_id)), "the footnote is drawn");
    assert!(!window.read(|v, _| v.beyond_line(&note, true)), "the footnote is not the body's next line");
}

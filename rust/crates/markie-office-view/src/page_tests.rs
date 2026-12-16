//! Page view's real pages (ENG-9525), headless with real text shaping: the
//! corpus's page files break where LibreOffice breaks them, each page shows
//! the header and footer Word picks with its page numbers, and a paragraph
//! split across pages answers clicks and draws the caret in the copy that
//! shows the text. A child of `view`, so it reaches the view's own state.

use gpui_kit::*;
use markie_office::model::{Block, TextPosition};

use super::frame_tests::{draw, open_view, test_app};
use super::page::{field_text, page_story, shown_story};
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

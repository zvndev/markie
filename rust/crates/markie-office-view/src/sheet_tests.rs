//! The sheet that draws only what is near the view (sheet.rs) against the
//! same view drawing every block, headless with real text shaping: every
//! paragraph sits on the same pixels, the sheet is as tall, and clicks and
//! arrow keys land on the same text (ENG-9512). A child of `view`, so it
//! reaches the view's own state.

use gpui_kit::*;
use markie_office::model::{Format, RunFormat, TextPosition};
use markie_office::rich_document::create_rich_document;

use crate::editor::WordEditor;

use super::frame_tests::{draw, fixture, open_view, test_app};
use crate::view::{ViewMode, WordView};

type Window = TestAppWindow<WordView>;

fn settle(app: &mut TestApp, window: &mut Window) {
    for _ in 0..200 {
        draw(app, window);
        if window.read(|v, _| v.sheet.slots.iter().all(|s| s.height.is_some())) {
            break;
        }
    }
    // One more, so the last batch's heights are drawn from.
    draw(app, window);
    draw(app, window);
}

fn scroll(app: &mut TestApp, window: &mut Window, y: f32) {
    window.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-y))));
    draw(app, window);
    draw(app, window);
}

/// Every paragraph drawn, with where it was painted: each copy's part on
/// screen, when Page view splits a paragraph across pages.
fn painted(window: &Window) -> Vec<(String, Bounds<Pixels>)> {
    let mut out: Vec<_> = window.read(|v, _| v.painted.borrow().iter().flat_map(|(id, p)| p.visible().map(|(_, b)| (id.clone(), b)).collect::<Vec<_>>()).collect());
    out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.top().partial_cmp(&b.1.top()).unwrap()));
    out
}

/// Paragraph `id`'s copy drawn at `bounds`, else its first copy.
fn copy_of(some: &[(String, Bounds<Pixels>)], id: &str, bounds: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    some.iter().filter(|(i, _)| i == id).find(|(_, b)| *b == bounds).or_else(|| some.iter().find(|(i, _)| i == id)).map(|(_, b)| *b)
}

fn extent(window: &Window) -> (Pixels, Point<Pixels>) {
    window.read(|v, _| (v.scroll.max_offset().y, v.scroll.offset()))
}

#[::core::prelude::v1::test]
fn the_sheet_draws_every_block_where_drawing_all_of_them_does() {
    let bytes = fixture(12);
    let size = size(px(1180.), px(820.));
    for (zoom, mode) in [(1.0, ViewMode::Page), (1.5, ViewMode::Page), (0.75, ViewMode::Continuous)] {
        let mut app = test_app();
        let mut all = open_view(&mut app, &bytes, size);
        let mut lazy = open_view(&mut app, &bytes, size);
        for (window, every) in [(&mut all, true), (&mut lazy, false)] {
            window.update(|v, _, _| {
                v.draw_all = every;
                v.set_zoom(zoom);
                v.mode = mode;
            });
        }
        settle(&mut app, &mut all);
        settle(&mut app, &mut lazy);
        let (max, _) = extent(&all);
        assert!(max > px(3000.), "the fixture is many screens tall");
        assert_eq!(extent(&lazy).0, max, "the sheet is as tall at zoom {zoom} in {mode:?}");
        for y in [0.0, 1234.5, f32::from(max) / 2.0, f32::from(max) - 300.0, f32::from(max) + 500.0] {
            scroll(&mut app, &mut all, y);
            scroll(&mut app, &mut lazy, y);
            assert_eq!(extent(&lazy), extent(&all), "scrolled to {y}");
            let (every, some) = (painted(&all), painted(&lazy));
            assert!(some.len() * 2 < every.len(), "only what is near the view is drawn: {} of {}", some.len(), every.len());
            let view = all.read(|v, _| v.scroll.bounds());
            let on_screen: Vec<_> = every.iter().filter(|(_, b)| b.bottom() > view.top() && b.top() < view.bottom()).collect();
            assert!(!on_screen.is_empty());
            for (id, bounds) in on_screen {
                let lazy_bounds = copy_of(&some, id, *bounds);
                assert_eq!(lazy_bounds, Some(*bounds), "paragraph {id} at zoom {zoom} in {mode:?}, scrolled to {y}");
            }
            // A click anywhere in the view finds the same text.
            for (fx, fy) in [(0.2, 0.1), (0.5, 0.5), (0.8, 0.93), (0.5, 0.999)] {
                let at = point(view.left() + view.size.width * fx, view.top() + view.size.height * fy);
                let hit = |w: &Window| w.read(|v, _| v.hit(at));
                assert_eq!(hit(&lazy), hit(&all), "a click at {at:?}, scrolled to {y}");
            }
        }
    }
}

/// The Word fidelity corpus: real Word looks (borders and shading, tab
/// stops, Word tables, numbering, pictures, text boxes, headers), zoomed in a
/// short window so each file is several screens tall and most of it is spacers.
#[::core::prelude::v1::test]
fn word_files_draw_where_drawing_every_block_does() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../markie-office/tests/fixtures/word-fidelity");
    let mut files: Vec<_> = std::fs::read_dir(&folder).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "docx")).collect();
    files.sort();
    assert!(files.len() >= 20, "the corpus is there: {}", files.len());
    let size = size(px(900.), px(240.));
    let (mut drawn, mut total) = (0, 0);
    for file in &files {
        let bytes = std::fs::read(file).unwrap();
        let name = file.file_name().unwrap().to_string_lossy();
        for (zoom, mode) in [(1.5, ViewMode::Page), (2.0, ViewMode::Continuous)] {
            let mut app = test_app();
            let mut all = open_view(&mut app, &bytes, size);
            let mut lazy = open_view(&mut app, &bytes, size);
            for (window, every) in [(&mut all, true), (&mut lazy, false)] {
                window.update(|v, _, _| {
                    v.draw_all = every;
                    v.set_zoom(zoom);
                    v.mode = mode;
                });
            }
            settle(&mut app, &mut all);
            settle(&mut app, &mut lazy);
            let (max, _) = extent(&all);
            assert_eq!(extent(&lazy).0, max, "{name}: the sheet is as tall at zoom {zoom} in {mode:?}");
            for y in [0.0, f32::from(max) / 3.0, f32::from(max) * 2.0 / 3.0, f32::from(max)] {
                scroll(&mut app, &mut all, y);
                scroll(&mut app, &mut lazy, y);
                assert_eq!(extent(&lazy), extent(&all), "{name}: scrolled to {y}");
                let (every, some) = (painted(&all), painted(&lazy));
                (drawn, total) = (drawn + some.len(), total + every.len());
                let view = all.read(|v, _| v.scroll.bounds());
                for (id, bounds) in every.iter().filter(|(_, b)| b.bottom() > view.top() && b.top() < view.bottom()) {
                    let lazy_bounds = copy_of(&some, id, *bounds);
                    assert_eq!(lazy_bounds, Some(*bounds), "{name}: paragraph {id} at zoom {zoom} in {mode:?}, scrolled to {y}");
                }
            }
        }
    }
    assert!(drawn * 3 < total * 2, "most of each file was spacers: {drawn} of {total} paragraphs drawn");
}

#[::core::prelude::v1::test]
fn caret_moves_and_reveals_match_drawing_every_block() {
    let bytes = fixture(12);
    let size = size(px(1180.), px(820.));
    let mut app = test_app();
    let mut all = open_view(&mut app, &bytes, size);
    let mut lazy = open_view(&mut app, &bytes, size);
    all.update(|v, _, _| v.draw_all = true);
    settle(&mut app, &mut all);
    settle(&mut app, &mut lazy);
    let caret = |w: &Window| w.read(|v, _| (v.editor.focus.clone(), v.caret_window_point(), v.scroll.offset()));
    // Arrow down through several screens: the view follows the caret.
    for _ in 0..60 {
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| {
                v.move_vertical(true, false);
                v.edited(window, cx);
            });
            draw(&mut app, window);
            draw(&mut app, window);
        }
        assert_eq!(caret(&lazy), caret(&all));
    }
    // To the end and back by the document edge, as Cmd-Down and Cmd-Up.
    for down in [true, false, true] {
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| {
                v.editor.move_to_document_edge(down, false);
                v.edited(window, cx);
            });
            draw(&mut app, window);
            draw(&mut app, window);
        }
        assert_eq!(caret(&lazy), caret(&all), "to the {} edge", if down { "end" } else { "start" });
    }
    // Arrow up from the end, past blocks the view has not drawn lately.
    for _ in 0..30 {
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| {
                v.move_vertical(false, true);
                v.edited(window, cx);
            });
            draw(&mut app, window);
            draw(&mut app, window);
        }
        assert_eq!(caret(&lazy), caret(&all));
    }
}

#[::core::prelude::v1::test]
fn a_caret_far_from_the_view_keeps_its_paragraph_drawn() {
    let bytes = fixture(12);
    let mut app = test_app();
    let mut lazy = open_view(&mut app, &bytes, size(px(1180.), px(820.)));
    settle(&mut app, &mut lazy);
    // The caret in the last paragraph, the view at the top.
    lazy.update(|v, _, _| {
        let last = v.editor.rich().paragraphs.last().unwrap().id.clone();
        v.editor.set_caret(TextPosition { paragraph_id: last, offset: 0 }, false);
    });
    scroll(&mut app, &mut lazy, 0.0);
    let (focus, drawn) = lazy.read(|v, _| (v.editor.focus.paragraph_id.clone(), v.painted.borrow().contains_key(&v.editor.focus.paragraph_id)));
    assert!(drawn, "{focus} is drawn so its caret and input geometry are known");
}

#[::core::prelude::v1::test]
fn a_zoom_or_a_mode_change_mid_document_lands_where_drawing_every_block_does() {
    let bytes = fixture(12);
    let mut app = test_app();
    let mut all = open_view(&mut app, &bytes, size(px(1180.), px(820.)));
    let mut lazy = open_view(&mut app, &bytes, size(px(1180.), px(820.)));
    all.update(|v, _, _| v.draw_all = true);
    settle(&mut app, &mut all);
    settle(&mut app, &mut lazy);
    let max = f32::from(extent(&all).0);
    let on_screen = |all: &Window, lazy: &Window, when: &str| {
        assert_eq!(lazy.read(|v, _| v.scroll.offset()), all.read(|v, _| v.scroll.offset()), "{when}");
        let view = all.read(|v, _| v.scroll.bounds());
        let some = painted(lazy);
        let every: Vec<_> = painted(all).into_iter().filter(|(_, b)| b.bottom() > view.top() && b.top() < view.bottom()).collect();
        assert!(every.len() > 3, "{when}");
        for (id, bounds) in every {
            assert_eq!(copy_of(&some, &id, bounds), Some(bounds), "{id} {when}");
        }
    };
    for y in [max * 0.45, max * 0.9] {
        scroll(&mut app, &mut all, y);
        scroll(&mut app, &mut lazy, y);
        // Zoom steps as a pinch or Cmd-plus makes them, then a mode switch:
        // the very first frame after each shows the same text in the same place.
        for (zoom, mode) in [(1.25, ViewMode::Page), (0.75, ViewMode::Page), (0.75, ViewMode::Continuous), (1.1, ViewMode::Continuous), (1.0, ViewMode::Page)] {
            for window in [&mut all, &mut lazy] {
                window.update(|v, _, cx| {
                    v.set_zoom(zoom);
                    v.mode = mode;
                    cx.notify();
                });
                draw(&mut app, window);
            }
            on_screen(&all, &lazy, &format!("the frame after zoom {zoom} in {mode:?}, from {y:.0}"));
            draw(&mut app, &all);
            draw(&mut app, &lazy);
            on_screen(&all, &lazy, &format!("the frame after that, zoom {zoom} in {mode:?}"));
        }
        settle(&mut app, &mut all);
        settle(&mut app, &mut lazy);
        on_screen(&all, &lazy, "settled");
    }
}

/// An editable document the engine makes: `count` paragraphs of differing length.
fn editable(app: &mut TestApp, count: usize) -> Window {
    let text: Vec<String> = (0..count).map(|i| format!("Paragraph {i}: {}", "Markie lays out every word of this line. ".repeat(1 + i % 7))).collect();
    let doc = create_rich_document(Format::Docx, &text.join("\n")).unwrap();
    assert!(doc.can_edit);
    let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(1180.), px(820.))))), ..Default::default() };
    app.open_window_with_options(options, move |window, cx| WordView::new(WordEditor::new(doc.clone()), window, cx))
}

#[::core::prelude::v1::test]
fn an_edit_off_screen_moves_the_view_as_drawing_every_block_does() {
    let mut app = test_app();
    let mut all = editable(&mut app, 200);
    let mut lazy = editable(&mut app, 200);
    all.update(|v, _, _| v.draw_all = true);
    settle(&mut app, &mut all);
    settle(&mut app, &mut lazy);
    let before = extent(&all).0;
    scroll(&mut app, &mut all, f32::from(before) - 200.0);
    scroll(&mut app, &mut lazy, f32::from(before) - 200.0);
    // Make the first two pages' text bigger while the view is at the end,
    // without revealing the selection: blocks far above change height.
    for window in [&mut all, &mut lazy] {
        window.update(|v, _, cx| {
            let ids: Vec<String> = v.editor.rich().paragraphs.iter().map(|p| p.id.clone()).collect();
            v.editor.select(TextPosition { paragraph_id: ids[0].clone(), offset: 0 }, TextPosition { paragraph_id: ids[15].clone(), offset: 3 });
            assert!(v.editor.format_selection(RunFormat { font_size_points: Some(Some(24.0)), ..Default::default() }), "{:?}", v.editor.error);
            cx.notify();
        });
    }
    let compare = |all: &Window, lazy: &Window, when: &str| {
        assert_eq!(extent(lazy), extent(all), "{when}");
        let view = all.read(|v, _| v.scroll.bounds());
        let some = painted(lazy);
        for (id, bounds) in painted(all).into_iter().filter(|(_, b)| b.bottom() > view.top() && b.top() < view.bottom()) {
            assert_eq!(copy_of(&some, &id, bounds), Some(bounds), "{id} {when}");
        }
    };
    // The very next frame already matches: changed blocks are drawn in the flow.
    draw(&mut app, &all);
    draw(&mut app, &lazy);
    assert!(extent(&all).0 > before + px(100.), "the edit made the sheet taller: {:?} from {before:?}", extent(&all).0);
    compare(&all, &lazy, "the frame after the edit");
    settle(&mut app, &mut all);
    settle(&mut app, &mut lazy);
    compare(&all, &lazy, "settled");
    let max = f32::from(extent(&all).0);
    scroll(&mut app, &mut all, max * 0.1);
    scroll(&mut app, &mut lazy, max * 0.1);
    compare(&all, &lazy, "back near the top");
}

/// In Page view the text at the view's top holds still from the first
/// frame. The rest of the screen holds still from the frame after the blocks
/// on it were first measured: the jump's own frame breaks its pages at those
/// blocks' estimated lines and rows (ENG-9525).
#[::core::prelude::v1::test]
fn the_view_holds_still_while_the_rest_of_the_document_is_measured() {
    let bytes = fixture(40);
    for mode in [ViewMode::Continuous, ViewMode::Page] {
        let mut app = test_app();
        let mut lazy = open_view_in(&mut app, &bytes, mode);
        draw(&mut app, &lazy);
        // Jump deep into blocks not measured yet, as dragging the scrollbar does.
        lazy.update(|v, _, _| v.scroll.set_offset(point(px(0.), px(-20000.))));
        draw(&mut app, &lazy);
        let on_screen = |w: &Window| {
            let view = w.read(|v, _| v.scroll.bounds());
            painted(w).into_iter().filter(|(_, b)| b.bottom() > view.top() && b.top() < view.bottom()).collect::<Vec<_>>()
        };
        let mut first = on_screen(&lazy);
        assert!(first.len() > 3);
        let mut frames = 0;
        while lazy.read(|v, _| v.sheet.slots.iter().any(|s| s.height.is_none())) {
            draw(&mut app, &lazy);
            let now = on_screen(&lazy);
            assert_eq!(now.first(), first.first(), "{mode:?}: the text at the top, frame {frames} of measuring");
            if mode == ViewMode::Page && frames == 0 {
                first = now;
            } else {
                assert_eq!(now, first, "{mode:?}: frame {frames} of measuring");
            }
            frames += 1;
            assert!(frames < 100);
        }
        assert!(frames > 2, "{mode:?}: measuring took several frames ({frames})");
        draw(&mut app, &lazy);
        assert_eq!(on_screen(&lazy), first, "{mode:?}");
    }
}

fn open_view_in(app: &mut TestApp, bytes: &[u8], mode: ViewMode) -> Window {
    let doc = markie_office::rich_document::open_rich_document(Format::Docx, bytes).unwrap();
    let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(1180.), px(820.))))), ..Default::default() };
    app.open_window_with_options(options, move |window, cx| {
        let mut view = WordView::new(WordEditor::new(doc), window, cx);
        view.mode = mode;
        view
    })
}

/// What the caret and the paragraphs on screen look like, in window
/// coordinates, from one view compared with the other.
fn same_view(all: &Window, lazy: &Window, when: &str) {
    let caret = |w: &Window| w.read(|v, _| v.caret_window_point());
    assert_eq!(caret(lazy), caret(all), "the caret, {when}");
    let view = all.read(|v, _| v.scroll.bounds());
    let some = painted(lazy);
    let every: Vec<_> = painted(all).into_iter().filter(|(_, b)| b.bottom() > view.top() && b.top() < view.bottom()).collect();
    assert!(every.len() > 3, "{when}");
    for (id, bounds) in every {
        assert_eq!(copy_of(&some, &id, bounds), Some(bounds), "{id} {when}");
    }
}

/// Far jumps a few frames after opening, while most of the document is
/// still to be measured: ⌘↓ (and PageDown, which does the same), a heading
/// in the middle as an Outline click or a Find match puts the caret there,
/// and ⌘↑. The frame after each reveal, and every frame of measuring after
/// it, shows the caret and the text where drawing every block does.
#[::core::prelude::v1::test]
fn a_far_jump_while_measuring_lands_where_drawing_every_block_does() {
    // Long enough that four jumps, four frames each, still find most of it unmeasured.
    let bytes = fixture(200);
    for mode in [ViewMode::Page, ViewMode::Continuous] {
        let mut app = test_app();
        // Opened in the mode: a switch lays out every block (and so measures them all).
        let mut all = open_view_in(&mut app, &bytes, mode);
        let mut lazy = open_view_in(&mut app, &bytes, mode);
        all.update(|v, _, _| v.draw_all = true);
        draw(&mut app, &all);
        draw(&mut app, &lazy);
        let unmeasured = |w: &Window| w.read(|v, _| v.sheet.slots.iter().filter(|s| s.height.is_none()).count());
        let heading = lazy.read(|v, _| {
            let headings: Vec<String> = v.editor.rich().paragraphs.iter().filter(|p| crate::layout::is_heading(p)).map(|p| p.id.clone()).collect();
            headings[headings.len() / 2].clone()
        });
        for jump in ["end", "heading", "start", "end"] {
            assert!(unmeasured(&lazy) > 2 * crate::sheet::MEASURE_PER_FRAME, "{mode:?}: the jump to the {jump} comes while measuring ({} left)", unmeasured(&lazy));
            for window in [&mut all, &mut lazy] {
                let heading = heading.clone();
                window.update(|v, window, cx| {
                    match jump {
                        "end" => v.editor.move_to_document_edge(true, false),
                        "start" => v.editor.move_to_document_edge(false, false),
                        _ => v.editor.set_caret(TextPosition { paragraph_id: heading, offset: 0 }, false),
                    }
                    v.edited(window, cx);
                });
                // The frame that reveals the caret, then the one that shows it.
                draw(&mut app, window);
                draw(&mut app, window);
            }
            same_view(&all, &lazy, &format!("{mode:?}: the frame after the jump to the {jump}"));
            for frame in 0..2 {
                draw(&mut app, &all);
                draw(&mut app, &lazy);
                same_view(&all, &lazy, &format!("{mode:?}: frame {frame} after the jump to the {jump}"));
            }
        }
        settle(&mut app, &mut all);
        settle(&mut app, &mut lazy);
        same_view(&all, &lazy, &format!("{mode:?}: settled"));
        // The scroll took a shift a frame while measuring: at 130,000 px an
        // f32 step is 0.008 px, so it may differ by that, below a pixel.
        let ((max, offset), (all_max, all_offset)) = (extent(&lazy), extent(&all));
        assert_eq!(max, all_max, "{mode:?}: settled, the sheet is as tall");
        assert!((offset.y - all_offset.y).abs() < px(0.05), "{mode:?}: settled at {offset:?}, {all_offset:?}");
    }
}

/// A paper or orientation change in Page view, with the view in the middle
/// of a long document: the very next frame lays the sheet out at the new
/// width, and every frame of measuring after it matches drawing every block.
#[::core::prelude::v1::test]
fn a_paper_change_lands_where_drawing_every_block_does() {
    let mut app = test_app();
    let mut all = editable(&mut app, 400);
    let mut lazy = editable(&mut app, 400);
    all.update(|v, _, _| v.draw_all = true);
    settle(&mut app, &mut all);
    settle(&mut app, &mut lazy);
    let max = f32::from(extent(&all).0);
    for window in [&mut all, &mut lazy] {
        scroll(&mut app, window, max * 0.5);
        // The caret on screen, as after a click in the text.
        window.update(|v, _, _| {
            let view = v.scroll.bounds();
            let at = point(view.left() + view.size.width * 0.5, view.top() + view.size.height * 0.4);
            let hit = v.hit(at).expect("text under the click");
            v.editor.set_caret(hit, false);
        });
        draw(&mut app, window);
    }
    same_view(&all, &lazy, "before the change");
    for command in ["layout-landscape", "layout-legal", "layout-portrait", "layout-a4"] {
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| v.command(command, window, cx));
            draw(&mut app, window);
        }
        same_view(&all, &lazy, &format!("the frame after {command}"));
        for frame in 0..3 {
            draw(&mut app, &all);
            draw(&mut app, &lazy);
            same_view(&all, &lazy, &format!("frame {frame} after {command}"));
        }
    }
    settle(&mut app, &mut all);
    settle(&mut app, &mut lazy);
    same_view(&all, &lazy, "settled");
    assert_eq!(extent(&lazy), extent(&all), "settled");
}


/// In Continuous view the column is 960 px at most. Opening the tool panel
/// or the outline beside a column at that cap moves nothing, so the frame
/// lays out only what is near the view; in a narrower window, where the
/// column does narrow, the frame lays out everything above the view again.
/// Either way the view shows what drawing every block shows.
#[::core::prelude::v1::test]
fn a_panel_beside_the_continuous_column_relays_out_only_when_the_column_narrows() {
    let bytes = fixture(40);
    for (width, narrows) in [(1600.0, false), (1180.0, true)] {
        let mut app = test_app();
        let mut all = open_view(&mut app, &bytes, size(px(width), px(820.)));
        let mut lazy = open_view(&mut app, &bytes, size(px(width), px(820.)));
        for (window, every) in [(&mut all, true), (&mut lazy, false)] {
            window.update(|v, _, _| {
                v.draw_all = every;
                v.mode = ViewMode::Continuous;
            });
        }
        settle(&mut app, &mut all);
        settle(&mut app, &mut lazy);
        let max = f32::from(extent(&all).0);
        scroll(&mut app, &mut all, max * 0.9);
        scroll(&mut app, &mut lazy, max * 0.9);
        let total = lazy.read(|v, _| v.sheet.slots.len());
        for (what, panel) in [("the tool panel", 0), ("the outline", 1), ("both closed", 2)] {
            for window in [&mut all, &mut lazy] {
                window.update(|v, window, cx| {
                    v.most_drawn = 0;
                    match panel {
                        0 => v.open_tool(crate::editor::Tool::Find, window, cx),
                        1 => v.outline = true,
                        _ => {
                            v.tool = None;
                            v.outline = false;
                        }
                    }
                    cx.notify();
                });
                draw(&mut app, window);
            }
            same_view(&all, &lazy, &format!("{width} px wide, the frame after {what}"));
            let drawn = lazy.read(|v, _| v.most_drawn);
            if narrows {
                assert_eq!(drawn, total, "{width} px: {what} changes the column's width, so every block is laid out again");
            } else {
                assert!(drawn * 4 < total, "{width} px: {what} leaves the column at its cap: {drawn} of {total} blocks laid out");
            }
            draw(&mut app, &all);
            draw(&mut app, &lazy);
            same_view(&all, &lazy, &format!("{width} px wide, the next frame after {what}"));
        }
    }
}

/// Incremental sheet block updates during typing, undo, redo, and table-cell
/// editing must match drawing every block pixel for pixel.
#[::core::prelude::v1::test]
fn incremental_typing_undo_and_redo_match_drawing_every_block() {
    let mut app = test_app();
    let mut all = editable(&mut app, 180);
    let mut lazy = editable(&mut app, 180);
    all.update(|v, _, _| v.draw_all = true);
    settle(&mut app, &mut all);
    settle(&mut app, &mut lazy);

    // Move caret to a middle paragraph and reveal it in both views.
    for window in [&mut all, &mut lazy] {
        window.update(|v, window, cx| {
            let middle = v.editor.rich().paragraphs[90].id.clone();
            v.editor.set_caret(TextPosition { paragraph_id: middle, offset: 0 }, false);
            v.edited(window, cx);
        });
        draw(&mut app, window);
        draw(&mut app, window);
    }
    same_view(&all, &lazy, "before typing");

    // Type enough text to wrap the paragraph onto new lines, one chunk at a time.
    for chunk in [
        "Typed ", "words ", "that ", "extend ", "this ", "paragraph ", "across ",
        "additional ", "lines ", "inside ", "the ", "incremental ", "sheet ", "path. ",
    ] {
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| v.replace_text_in_range(None, chunk, window, cx));
            draw(&mut app, window);
            draw(&mut app, window);
        }
        same_view(&all, &lazy, &format!("after typing {chunk:?}"));
        assert_eq!(extent(&lazy), extent(&all), "extent after typing {chunk:?}");
    }

    // Undo and redo incrementally.
    for step in 0..5 {
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| {
                v.editor.undo();
                v.edited(window, cx);
            });
            draw(&mut app, window);
            draw(&mut app, window);
        }
        same_view(&all, &lazy, &format!("after undo {step}"));
        assert_eq!(extent(&lazy), extent(&all), "extent after undo {step}");
    }
    for step in 0..5 {
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| {
                v.editor.redo();
                v.edited(window, cx);
            });
            draw(&mut app, window);
            draw(&mut app, window);
        }
        same_view(&all, &lazy, &format!("after redo {step}"));
        assert_eq!(extent(&lazy), extent(&all), "extent after redo {step}");
    }

    // Insert a table and type inside a cell to exercise the incremental table block path.
    for window in [&mut all, &mut lazy] {
        window.update(|v, window, cx| {
            assert!(v.editor.insert_table(2, 2));
            v.edited(window, cx);
        });
        draw(&mut app, window);
        draw(&mut app, window);
    }
    for chunk in ["Cell ", "text ", "updated ", "incrementally."] {
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| v.replace_text_in_range(None, chunk, window, cx));
            draw(&mut app, window);
            draw(&mut app, window);
        }
        same_view(&all, &lazy, &format!("after table cell typing {chunk:?}"));
        assert_eq!(extent(&lazy), extent(&all), "extent after table cell typing {chunk:?}");
    }
}

/// Incremental structural splices (Enter mid-paragraph, Enter at end,
/// Backspace-join, Delete-join, cross-paragraph delete, table-cell Enter/join,
/// and undo/redo) must match drawing every block pixel for pixel in both Page
/// and Continuous views without rebuilding the whole sheet.
#[::core::prelude::v1::test]
fn incremental_structural_splices_match_drawing_every_block() {
    for mode in [ViewMode::Page, ViewMode::Continuous] {
        let mut app = test_app();
        let mut all = editable(&mut app, 120);
        let mut lazy = editable(&mut app, 120);
        for (window, every) in [(&mut all, true), (&mut lazy, false)] {
            window.update(|v, _, _| {
                v.draw_all = every;
                v.mode = mode;
            });
        }
        settle(&mut app, &mut all);
        settle(&mut app, &mut lazy);

        // Reveal paragraph 60 in both views.
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| {
                let mid = v.editor.rich().paragraphs[60].id.clone();
                v.editor.set_caret(TextPosition { paragraph_id: mid, offset: 15 }, false);
                v.edited(window, cx);
            });
            draw(&mut app, window);
            draw(&mut app, window);
        }
        same_view(&all, &lazy, &format!("{mode:?}: before splices"));
        let sg0 = lazy.read(|v, _| v.editor.structure_generation());

        let step = |app: &mut TestApp, all: &mut Window, lazy: &mut Window, label: &str, f: fn(&mut WordView)| {
            for window in [&mut *all, &mut *lazy] {
                window.update(|v, window, cx| {
                    f(v);
                    v.edited(window, cx);
                });
                draw(app, window);
                draw(app, window);
            }
            assert_eq!(lazy.read(|v, _| v.editor.structure_generation()), sg0, "{mode:?}: {label} stayed in place");
            same_view(all, lazy, &format!("{mode:?}: {label}"));
            assert_eq!(extent(lazy), extent(all), "{mode:?}: extent after {label}");
        };

        // 1. Enter mid-paragraph
        step(&mut app, &mut all, &mut lazy, "enter mid", |v| {
            assert!(v.editor.split());
        });
        // 2. Enter at paragraph end
        step(&mut app, &mut all, &mut lazy, "enter end", |v| {
            let pid = v.editor.focus.paragraph_id.clone();
            let end = v.editor.paragraph(&pid).unwrap().text.len();
            v.editor.set_caret(TextPosition { paragraph_id: pid, offset: end }, false);
            assert!(v.editor.split());
        });
        // 3. Backspace at paragraph start (joins back)
        step(&mut app, &mut all, &mut lazy, "backspace join", |v| {
            assert!(v.editor.backspace());
        });
        // 4. Delete at paragraph end (joins with next)
        step(&mut app, &mut all, &mut lazy, "delete join", |v| {
            let pid = v.editor.focus.paragraph_id.clone();
            let end = v.editor.paragraph(&pid).unwrap().text.len();
            v.editor.set_caret(TextPosition { paragraph_id: pid, offset: end }, false);
            assert!(v.editor.delete_forward());
        });
        // 5. Cross-paragraph selection delete
        step(&mut app, &mut all, &mut lazy, "cross-para delete", |v| {
            let a = v.editor.rich().paragraphs[60].id.clone();
            let b = v.editor.rich().paragraphs[62].id.clone();
            v.editor.select(TextPosition { paragraph_id: a, offset: 5 }, TextPosition { paragraph_id: b, offset: 8 });
            assert!(v.editor.backspace());
        });
        // 6. Undo all 5 structural edits incrementally
        for i in 0..5 {
            step(&mut app, &mut all, &mut lazy, &format!("undo {i}"), |v| v.editor.undo());
        }
        // 7. Redo 3 structural edits incrementally
        for i in 0..3 {
            step(&mut app, &mut all, &mut lazy, &format!("redo {i}"), |v| v.editor.redo());
        }
        // 7b. In-place single-paragraph formatting (bold + alignment + undo)
        step(&mut app, &mut all, &mut lazy, "bold caret run", |v| {
            assert!(v.editor.toggle_bold());
        });
        step(&mut app, &mut all, &mut lazy, "align center", |v| {
            assert!(v.editor.align("center"));
        });
        step(&mut app, &mut all, &mut lazy, "undo align", |v| v.editor.undo());
        step(&mut app, &mut all, &mut lazy, "undo bold", |v| v.editor.undo());

        // 8. Table-cell Enter & Backspace join
        for window in [&mut all, &mut lazy] {
            window.update(|v, window, cx| {
                assert!(v.editor.insert_table(2, 2));
                v.edited(window, cx);
            });
            draw(&mut app, window);
            draw(&mut app, window);
        }
        let sg_table = lazy.read(|v, _| v.editor.structure_generation());
        for (label, op) in [
            ("table cell type", (|v: &mut WordView| { assert!(v.editor.replace_selection("CellOne")); }) as fn(&mut WordView)),
            ("table cell enter", |v: &mut WordView| { assert!(v.editor.split()); }),
            ("table cell type2", |v: &mut WordView| { assert!(v.editor.replace_selection("CellTwo")); }),
            ("table cell undo", |v: &mut WordView| v.editor.undo()),
            ("table cell undo2", |v: &mut WordView| v.editor.undo()),
        ] {
            for window in [&mut all, &mut lazy] {
                window.update(|v, window, cx| {
                    op(v);
                    v.edited(window, cx);
                });
                draw(&mut app, window);
                draw(&mut app, window);
            }
            assert_eq!(lazy.read(|v, _| v.editor.structure_generation()), sg_table, "{mode:?}: {label}");
            same_view(&all, &lazy, &format!("{mode:?}: {label}"));
            assert_eq!(extent(&lazy), extent(&all), "{mode:?}: extent after {label}");
        }
    }
}

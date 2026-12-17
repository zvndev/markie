//! The Word view's frame cost, headless: GPUI's test platform with the real
//! CoreText text system, so no window reaches the screen (ENG-9512).
//!
//! `frame_cost` is the benchmark. It is ignored by default; run it with
//! `cargo test -p markie-office-view --release --lib frame_cost -- --ignored --nocapture`.
//! A child of `view`, so it reaches the view's own state.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use markie_office::model::Format;
use markie_office::rich_document::open_rich_document;
use markie_office::zip::{ZipEntry, write_zip};

use crate::editor::WordEditor;
use crate::view::{ViewMode, WordView};

/// The benchmark fixture of `scripts/bench/gen-fixtures.py`, any length: per
/// page a heading, six paragraphs of four sentences, a 4 by 3 table on every
/// fifth page and a hard page break.
pub(crate) fn fixture(pages: usize) -> Vec<u8> {
    const WORDS: [&str; 24] = [
        "markdown", "editor", "document", "paragraph", "heading", "table", "render", "native", "window", "scroll", "layout", "pixel",
        "frame", "cursor", "select", "search", "folder", "library", "export", "theme", "glyph", "shader", "buffer", "anchor",
    ];
    let mut seed = 50u64;
    let mut next = move |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) as usize) % n
    };
    let mut sentence = || {
        let len = 8 + next(10);
        let mut words: Vec<String> = (0..len).map(|_| WORDS[next(WORDS.len())].to_string()).collect();
        words[0][..1].make_ascii_uppercase();
        format!("{}.", words.join(" "))
    };
    let mut body = String::new();
    for p in 0..pages {
        body.push_str(&format!(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Page {}: {}</w:t></w:r></w:p>"#, p + 1, WORDS[p % WORDS.len()]));
        for _ in 0..6 {
            let text = (0..4).map(|_| sentence()).collect::<Vec<_>>().join(" ");
            body.push_str(&format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#));
        }
        if p % 5 == 2 {
            let cells: String = (0..3).map(|c| format!("<w:tc><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:tc>", WORDS[(p + c) % WORDS.len()])).collect();
            body.push_str(r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr>"#);
            for _ in 0..4 {
                body.push_str(&format!("<w:tr>{cells}</w:tr>"));
            }
            body.push_str("</w:tbl>");
        }
        if p + 1 < pages {
            body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
        }
    }
    docx(&body, "")
}

/// A Letter-size document of `body`, with one inch margins and `section`'s
/// extra section properties, such as its columns.
pub(crate) fn docx(body: &str, section: &str) -> Vec<u8> {
    docx_with_notes(body, section, &[])
}

/// `docx` with footnotes: `<w:footnoteReference w:id="1"/>` in `body` marks the first of `notes`.
pub(crate) fn docx_with_notes(body: &str, section: &str, notes: &[&str]) -> Vec<u8> {
    let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {w}><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>{section}</w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles {w}><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style></w:styles>"#
    );
    let (note_type, note_rel) = if notes.is_empty() {
        ("", "")
    } else {
        (
            r#"<Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>"#,
            r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>"#,
        )
    };
    let types = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>{note_type}</Types>"#
    );
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>{note_rel}</Relationships>"#
    );
    let mut entries = vec![
        ZipEntry::new("[Content_Types].xml", types),
        ZipEntry::new("_rels/.rels", rels),
        ZipEntry::new("word/document.xml", document),
        ZipEntry::new("word/styles.xml", styles),
        ZipEntry::new("word/_rels/document.xml.rels", doc_rels),
    ];
    if !notes.is_empty() {
        let mut xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes {w}><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#
        );
        for (k, text) in notes.iter().enumerate() {
            xml.push_str(&format!(r#"<w:footnote w:id="{}"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> {text}</w:t></w:r></w:p></w:footnote>"#, k + 1));
        }
        xml.push_str("</w:footnotes>");
        entries.push(ZipEntry::new("word/footnotes.xml", xml));
    }
    write_zip(&entries, Default::default()).unwrap()
}

/// A table of `rows` rows of `cells` cells, each cell `lines` one-line paragraphs.
pub(crate) fn table_body(rows: usize, cells: usize, lines: usize) -> String {
    let mut body = String::from(r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr>"#);
    for r in 0..rows {
        body.push_str("<w:tr>");
        for c in 0..cells {
            body.push_str("<w:tc>");
            for k in 0..lines {
                body.push_str(&format!("<w:p><w:r><w:t>{r}.{c}.{k}</w:t></w:r></w:p>"));
            }
            body.push_str("</w:tc>");
        }
        body.push_str("</w:tr>");
    }
    body.push_str("</w:tbl><w:p><w:r><w:t>After the table.</w:t></w:r></w:p>");
    body
}

pub(crate) fn test_app() -> TestApp {
    let mut app = TestApp::with_text_system(Arc::new(gpui_apple::AppleTextSystem::new()));
    app.update(gpui_kit::init);
    app
}

pub(crate) fn open_view(app: &mut TestApp, bytes: &[u8], size: Size<Pixels>) -> TestAppWindow<WordView> {
    open_format(app, Format::Docx, bytes, size)
}

pub(crate) fn open_format(app: &mut TestApp, format: Format, bytes: &[u8], size: Size<Pixels>) -> TestAppWindow<WordView> {
    let doc = open_rich_document(format, bytes).unwrap();
    let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size))), ..Default::default() };
    app.open_window_with_options(options, move |window, cx| WordView::new(WordEditor::new(doc), window, cx))
}

/// One frame: render, layout, prepaint and paint, as the platform's frame
/// callback runs them. Returns how long it took.
pub(crate) fn draw(app: &mut TestApp, window: &TestAppWindow<WordView>) -> Duration {
    let handle: AnyWindowHandle = window.handle().into();
    app.update(|cx| {
        handle
            .update(cx, |_, window, cx| {
                window.refresh();
                let start = Instant::now();
                window.draw(cx).clear(cx);
                start.elapsed()
            })
            .unwrap()
    })
}

/// Scroll the page so `y` pixels of it are above the viewport.
pub(crate) fn scroll_to(window: &mut TestAppWindow<WordView>, y: f32) {
    window.update(|view, _, _| view.scroll.set_offset(point(px(0.), px(-y))));
}

pub(crate) fn content_height(window: &mut TestAppWindow<WordView>) -> f32 {
    window.update(|view, _, _| f32::from(view.scroll.max_offset().y + view.scroll.bounds().size.height))
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn summary(mut values: Vec<f64>) -> String {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = values[values.len() / 2];
    format!("median {median:.2} ms, worst {:.2} ms (n={})", values.last().unwrap(), values.len())
}

/// One key press: the editor's work and the frame it paints, as the iPad
/// perf test's `key` event times it.
fn key(app: &mut TestApp, window: &mut TestAppWindow<WordView>, f: impl FnOnce(&mut WordView, &mut Window, &mut Context<WordView>)) -> f64 {
    let start = Instant::now();
    window.update(f);
    draw(app, window);
    ms(start.elapsed())
}

#[::core::prelude::v1::test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn frame_cost() {
    // The parity audit's iPad simulator window, in points, and a Mac window.
    for (label, size) in [("iPad 1180x820", size(px(1180.), px(820.))), ("Mac 1440x900", size(px(1440.), px(900.)))] {
        for pages in [50usize, 500] {
            let bytes = fixture(pages);
            let mut app = test_app();
            let started = Instant::now();
            let mut window = open_view(&mut app, &bytes, size);
            let first = draw(&mut app, &window);
            let open = started.elapsed();
            // Frames until the sheet stops changing height: the new view
            // measures the document a batch a frame after opening.
            let mut settling = Vec::new();
            let mut height = content_height(&mut window);
            let mut still = 0;
            while still < 3 && settling.len() < 400 {
                settling.push(ms(draw(&mut app, &window)));
                let now = content_height(&mut window);
                still = if now == height { still + 1 } else { 0 };
                height = now;
            }
            // A fast swipe: 60 frames of 40 px each, from the top, the middle and near the end.
            let mut frames = Vec::new();
            for start in [0.0, height / 2.0, (height - 4000.0).max(0.0)] {
                for i in 0..60 {
                    scroll_to(&mut window, start + i as f32 * 40.0);
                    frames.push(ms(draw(&mut app, &window)));
                }
            }
            // testHPerf's keys, from the top: shift-down ten times, select
            // all, left, then command-down to the end.
            scroll_to(&mut window, 0.0);
            draw(&mut app, &window);
            let mut keys = Vec::new();
            for _ in 0..10 {
                keys.push(key(&mut app, &mut window, |v, window, cx| {
                    v.move_vertical(true, true);
                    v.edited(window, cx);
                }));
            }
            keys.push(key(&mut app, &mut window, |v, window, cx| {
                v.editor.select_all();
                v.changed(window, cx);
            }));
            keys.push(key(&mut app, &mut window, |v, window, cx| {
                v.editor.move_horizontal(false, false);
                v.edited(window, cx);
            }));
            keys.push(key(&mut app, &mut window, |v, window, cx| {
                v.editor.move_to_document_edge(true, false);
                v.edited(window, cx);
            }));
            // The caret's reveal scrolls in the next frame.
            keys.push(ms(draw(&mut app, &window)));
            // A zoom step, as a pinch makes: the first frame after it.
            window.update(|view, _, _| view.set_zoom(1.25));
            let zoomed = ms(draw(&mut app, &window));
            println!(
                "{label}, {pages} pages: open {:.1} ms (first frame {:.1} ms), {} frames to settle ({}), content {:.0} px, scroll frame {}, key {}, first frame after zoom {zoomed:.1} ms",
                ms(open),
                ms(first),
                settling.len(),
                summary(settling),
                height,
                summary(frames),
                summary(keys)
            );
        }
    }
}

/// The frames after zoom steps at the end of a long document, where every
/// block above the view is laid out again (sheet.rs `plan_from`).
#[::core::prelude::v1::test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn zoom_cost() {
    let bytes = fixture(500);
    let mut app = test_app();
    let mut window = open_view(&mut app, &bytes, size(px(1180.), px(820.)));
    for _ in 0..200 {
        draw(&mut app, &window);
    }
    window.update(|v, window, cx| {
        v.editor.move_to_document_edge(true, false);
        v.edited(window, cx);
    });
    draw(&mut app, &window);
    draw(&mut app, &window);
    // The test app draws a frame of its own when an update notifies the
    // view, which `draw` does not time: a change is timed by the clock from
    // before the update to after the first frame `draw` runs, with the most
    // blocks any frame on the way laid out.
    let total = window.read(|v, _| v.sheet.slots.len());
    let change = |app: &mut TestApp, window: &mut TestAppWindow<WordView>, f: &mut dyn FnMut(&mut WordView, &mut Window, &mut Context<WordView>)| {
        let start = Instant::now();
        window.update(|v, window, cx| {
            v.most_drawn = 0;
            f(v, window, cx);
        });
        let update = start.elapsed();
        let own = draw(app, window);
        let first = ms(start.elapsed());
        let laid = window.read(|v, _| v.most_drawn);
        let next = ms(draw(app, window));
        let third = ms(draw(app, window));
        format!(
            "first frame {first:.1} ms ({laid} of {total} blocks laid out; the update {:.1} ms, draw's own frame {:.1} ms), then {next:.1} ms, {third:.1} ms",
            ms(update),
            ms(own)
        )
    };
    for zoom in [1.25, 1.0, 1.25, 0.9, 1.0] {
        let line = change(&mut app, &mut window, &mut |view, _, _| view.set_zoom(zoom));
        println!("zoom {zoom}: {line}");
    }
    // Changes whose estimates are not scaled heights lay out every block
    // for one frame, wherever the view is: a mode switch, and in a column
    // narrower than its cap, a panel opening beside it.
    for (label, at_end) in [("at the end", true), ("at the start", false)] {
        window.update(|v, window, cx| {
            v.editor.move_to_document_edge(at_end, false);
            v.edited(window, cx);
        });
        for _ in 0..3 {
            draw(&mut app, &window);
        }
        for mode in [ViewMode::Continuous, ViewMode::Page] {
            let line = change(&mut app, &mut window, &mut |v, _, cx| {
                v.mode = mode;
                cx.notify();
            });
            println!("{label}, switch to {mode:?}: {line}");
        }
    }
    window.update(|v, _, cx| {
        v.mode = ViewMode::Continuous;
        cx.notify();
    });
    for _ in 0..3 {
        draw(&mut app, &window);
    }
    // 1180 px less the tool panel leaves the column narrower than 960 px.
    for open in [true, false] {
        let line = change(&mut app, &mut window, &mut |v, window, cx| {
            if open { v.open_tool(crate::editor::Tool::Find, window, cx) } else { v.tool = None }
            cx.notify();
        });
        println!("at the start, continuous, tool panel {}: {line}", if open { "opened" } else { "closed" });
    }
}

/// Like `fixture`, with valid `<w:tblGrid>` on each table so the document
/// opens editable. When `word_markers` is true, paragraphs also carry Word's
/// `w:proofErr` and `w:lastRenderedPageBreak` markers as Word-saved files do.
pub(crate) fn editable_fixture(pages: usize, word_markers: bool) -> Vec<u8> {
    const WORDS: [&str; 24] = [
        "markdown", "editor", "document", "paragraph", "heading", "table", "render", "native", "window", "scroll", "layout", "pixel",
        "frame", "cursor", "select", "search", "folder", "library", "export", "theme", "glyph", "shader", "buffer", "anchor",
    ];
    let mut seed = 50u64;
    let mut next = move |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) as usize) % n
    };
    let mut sentence = || {
        let len = 8 + next(10);
        let mut words: Vec<String> = (0..len).map(|_| WORDS[next(WORDS.len())].to_string()).collect();
        words[0][..1].make_ascii_uppercase();
        format!("{}.", words.join(" "))
    };
    let mut body = String::new();
    for p in 0..pages {
        body.push_str(&format!(
            r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Page {}: {}</w:t></w:r></w:p>"#,
            p + 1,
            WORDS[p % WORDS.len()]
        ));
        for k in 0..6 {
            let text = (0..4).map(|_| sentence()).collect::<Vec<_>>().join(" ");
            if word_markers {
                let split = text.len() / 2;
                let first = &text[..split];
                let second = &text[split..];
                if k % 2 == 0 {
                    body.push_str(&format!(
                        r#"<w:p><w:proofErr w:type="spellStart"/><w:r><w:t xml:space="preserve">{first}</w:t><w:lastRenderedPageBreak/><w:t xml:space="preserve">{second}</w:t></w:r><w:proofErr w:type="spellEnd"/></w:p>"#
                    ));
                } else {
                    body.push_str(&format!(
                        r#"<w:p><w:proofErr w:type="gramStart"/><w:r><w:t xml:space="preserve">{text}</w:t><w:lastRenderedPageBreak/></w:r><w:proofErr w:type="gramEnd"/></w:p>"#
                    ));
                }
            } else {
                body.push_str(&format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#));
            }
        }
        if p % 5 == 2 {
            let cells: String = (0..3)
                .map(|c| format!("<w:tc><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:tc>", WORDS[(p + c) % WORDS.len()]))
                .collect();
            body.push_str(
                r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/><w:gridCol w:w="2880"/></w:tblGrid>"#,
            );
            for _ in 0..4 {
                body.push_str(&format!("<w:tr>{cells}</w:tr>"));
            }
            body.push_str("</w:tbl>");
        }
        if p + 1 < pages {
            body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
        }
    }
    docx(&body, "")
}

/// Common editing operations in the middle of a long document, through the
/// editor and view as user input arrives: typing, Enter, Backspace, Delete,
/// selection deletes, one-line paste, first-key on Word-saved paragraphs with
/// proofing/pagination markers, undo, and export, in both Mac and iPad-sized
/// windows at 50 and 500 pages.
#[::core::prelude::v1::test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn type_cost() {
    use markie_office::model::{Block, TextPosition};

    let measure = |app: &mut TestApp,
                   window: &mut TestAppWindow<WordView>,
                   f: &mut dyn FnMut(&mut WordView, &mut Window, &mut Context<WordView>)|
     -> (f64, f64) {
        let start = Instant::now();
        let edit_ms = window.update(|v, window, cx| {
            let t = Instant::now();
            f(v, window, cx);
            ms(t.elapsed())
        });
        draw(app, window);
        (ms(start.elapsed()), edit_ms)
    };

    for (label, viewport) in [("Mac 1440x900", size(px(1440.), px(900.))), ("iPad 1180x820", size(px(1180.), px(820.)))] {
        for pages in [50usize, 500] {
            let bytes = editable_fixture(pages, false);
            let mut app = test_app();
            let mut window = open_view(&mut app, &bytes, viewport);
            for _ in 0..300 {
                draw(&mut app, &window);
                if window.read(|v, _| v.sheet.slots.iter().all(|s| s.height.is_some())) {
                    break;
                }
            }
            let editable = window.read(|v, _| v.editor.can_mutate());
            assert!(editable, "the editable fixture must open editable");

            // Find two consecutive runs of 6 plain body paragraphs near the
            // middle of the document (no headings, tables, or page breaks
            // between them).
            let (page_a, page_b): (Vec<String>, Vec<String>) = window.read(|v, _| {
                let doc = v.editor.rich();
                let mut runs: Vec<Vec<String>> = Vec::new();
                let mut cur: Vec<String> = Vec::new();
                for b in &doc.blocks {
                    match b {
                        Block::Paragraph(id)
                            if doc.paragraph(id).is_some_and(|p| {
                                p.style_id.is_none() && p.text.len() > 80 && p.runs.iter().all(|r| r.page_breaks.is_empty())
                            }) =>
                        {
                            cur.push(id.clone());
                        }
                        _ => {
                            if cur.len() >= 6 {
                                runs.push(std::mem::take(&mut cur));
                            } else {
                                cur.clear();
                            }
                        }
                    }
                }
                if cur.len() >= 6 {
                    runs.push(cur);
                }
                let mid = runs.len() / 2;
                (runs[mid].clone(), runs[mid + 1].clone())
            });

            // Reveal the middle region before timing.
            window.update(|v, window, cx| {
                v.editor.set_caret(TextPosition { paragraph_id: page_a[0].clone(), offset: 20 }, false);
                v.edited(window, cx);
            });
            draw(&mut app, &window);
            draw(&mut app, &window);

            // 1. Typing inside a paragraph
            let mut typed = Vec::new();
            let mut typed_eng = Vec::new();
            for c in "markie types here".chars() {
                let s = c.to_string();
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    v.replace_text_in_range(None, &s, window, cx);
                });
                typed.push(tot);
                typed_eng.push(eng);
            }

            // 2. Plain Backspace inside a paragraph
            let mut plain_bs = Vec::new();
            let mut plain_bs_eng = Vec::new();
            for _ in 0..8 {
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    assert!(v.editor.backspace());
                    v.edited(window, cx);
                });
                plain_bs.push(tot);
                plain_bs_eng.push(eng);
            }

            // 3. Enter mid-paragraph (5 iterations)
            let mut enter_mid = Vec::new();
            let mut enter_mid_eng = Vec::new();
            for pid in &page_a[1..6] {
                window.update(|v, window, cx| {
                    let mid = v.editor.paragraph(pid).unwrap().text.len() / 2;
                    let mid = crate::text::snap_back(&v.editor.paragraph(pid).unwrap().text, mid);
                    v.editor.set_caret(TextPosition { paragraph_id: pid.clone(), offset: mid }, false);
                    v.edited(window, cx);
                });
                draw(&mut app, &window);
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    assert!(v.editor.split());
                    v.edited(window, cx);
                });
                enter_mid.push(tot);
                enter_mid_eng.push(eng);
            }

            // 4. Enter at paragraph end (5 iterations)
            let mut enter_end = Vec::new();
            let mut enter_end_eng = Vec::new();
            for pid in &page_a[1..6] {
                window.update(|v, window, cx| {
                    let end = v.editor.paragraph(pid).unwrap().text.len();
                    v.editor.set_caret(TextPosition { paragraph_id: pid.clone(), offset: end }, false);
                    v.edited(window, cx);
                });
                draw(&mut app, &window);
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    assert!(v.editor.split());
                    v.edited(window, cx);
                });
                enter_end.push(tot);
                enter_end_eng.push(eng);
            }

            // 5. Backspace at paragraph start (joins with previous, 5 iterations)
            let mut bs_start = Vec::new();
            let mut bs_start_eng = Vec::new();
            for pid in &page_a[1..6] {
                window.update(|v, window, cx| {
                    let idx = v.editor.paragraph_index(pid).unwrap();
                    let next_id = v.editor.rich().paragraphs[idx + 1].id.clone();
                    v.editor.set_caret(TextPosition { paragraph_id: next_id, offset: 0 }, false);
                    v.edited(window, cx);
                });
                draw(&mut app, &window);
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    assert!(v.editor.backspace());
                    v.edited(window, cx);
                });
                bs_start.push(tot);
                bs_start_eng.push(eng);
            }

            // 6. Delete at paragraph end (joins with next, 5 iterations)
            let mut del_end = Vec::new();
            let mut del_end_eng = Vec::new();
            for pid in &page_a[1..6] {
                window.update(|v, window, cx| {
                    let end = v.editor.paragraph(pid).unwrap().text.len();
                    v.editor.set_caret(TextPosition { paragraph_id: pid.clone(), offset: end }, false);
                    v.edited(window, cx);
                });
                draw(&mut app, &window);
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    assert!(v.editor.delete_forward());
                    v.edited(window, cx);
                });
                del_end.push(tot);
                del_end_eng.push(eng);
            }

            // 7. Delete selection inside one paragraph (5 iterations)
            let mut del_sel_in = Vec::new();
            let mut del_sel_in_eng = Vec::new();
            for pid in &page_b[0..5] {
                window.update(|v, window, cx| {
                    v.editor.select(
                        TextPosition { paragraph_id: pid.clone(), offset: 5 },
                        TextPosition { paragraph_id: pid.clone(), offset: 30 },
                    );
                    v.edited(window, cx);
                });
                draw(&mut app, &window);
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    assert!(v.editor.backspace());
                    v.edited(window, cx);
                });
                del_sel_in.push(tot);
                del_sel_in_eng.push(eng);
            }

            // 8. Delete selection across paragraphs (3 iterations)
            let mut del_sel_cross = Vec::new();
            let mut del_sel_cross_eng = Vec::new();
            for pair in page_b[0..6].as_chunks::<2>().0 {
                let (a, b) = (pair[0].clone(), pair[1].clone());
                window.update(|v, window, cx| {
                    v.editor.select(
                        TextPosition { paragraph_id: a.clone(), offset: 10 },
                        TextPosition { paragraph_id: b.clone(), offset: 15 },
                    );
                    v.edited(window, cx);
                });
                draw(&mut app, &window);
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    assert!(v.editor.backspace());
                    v.edited(window, cx);
                });
                del_sel_cross.push(tot);
                del_sel_cross_eng.push(eng);
            }

            // 9. Paste one line (5 iterations)
            let mut paste_line = Vec::new();
            let mut paste_line_eng = Vec::new();
            for _ in 0..5 {
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    assert!(v.editor.paste("pasted single line "));
                    v.edited(window, cx);
                });
                paste_line.push(tot);
                paste_line_eng.push(eng);
            }

            // 10. Undo (covering paste, cross-para delete, in-para delete, joins, enters)
            let mut undos = Vec::new();
            let mut undos_eng = Vec::new();
            for _ in 0..10 {
                let (tot, eng) = measure(&mut app, &mut window, &mut |v, window, cx| {
                    v.editor.undo();
                    v.edited(window, cx);
                });
                undos.push(tot);
                undos_eng.push(eng);
            }

            let export_ms = window.read(|v, _| {
                let t = Instant::now();
                let bytes = v.editor.export().unwrap();
                assert!(!bytes.is_empty());
                ms(t.elapsed())
            });

            // 11. First key in untouched paragraphs of a Word-saved file carrying
            // w:proofErr and w:lastRenderedPageBreak markers.
            let word_bytes = editable_fixture(pages, true);
            let mut wapp = test_app();
            let mut wwin = open_view(&mut wapp, &word_bytes, viewport);
            for _ in 0..300 {
                draw(&mut wapp, &wwin);
                if wwin.read(|v, _| v.sheet.slots.iter().all(|s| s.height.is_some())) {
                    break;
                }
            }
            assert!(wwin.read(|v, _| v.editor.can_mutate()));
            let word_paras: Vec<String> = wwin.read(|v, _| {
                let doc = v.editor.rich();
                let body_paras: Vec<String> = doc
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        Block::Paragraph(id) => {
                            let p = doc.paragraph(id)?;
                            (p.style_id.is_none() && p.text.len() > 80 && p.runs.iter().all(|r| r.page_breaks.is_empty())).then(|| id.clone())
                        }
                        Block::Table(_) => None,
                    })
                    .collect();
                let mid = body_paras.len() / 2;
                body_paras[mid..mid + 6].to_vec()
            });
            wwin.update(|v, window, cx| {
                v.editor.set_caret(TextPosition { paragraph_id: word_paras[0].clone(), offset: 5 }, false);
                v.edited(window, cx);
            });
            draw(&mut wapp, &wwin);
            draw(&mut wapp, &wwin);
            let mut first_key = Vec::new();
            let mut first_key_eng = Vec::new();
            for pid in &word_paras {
                wwin.update(|v, window, cx| {
                    v.editor.set_caret(TextPosition { paragraph_id: pid.clone(), offset: 5 }, false);
                    v.edited(window, cx);
                });
                draw(&mut wapp, &wwin);
                let (tot, eng) = measure(&mut wapp, &mut wwin, &mut |v, window, cx| {
                    v.replace_text_in_range(None, "x", window, cx);
                });
                first_key.push(tot);
                first_key_eng.push(eng);
            }

            println!("=== {label}, {pages} pages ===");
            println!("  typed char:          {} (engine: {})", summary(typed), summary(typed_eng));
            println!("  plain backspace:     {} (engine: {})", summary(plain_bs), summary(plain_bs_eng));
            println!("  enter mid-para:      {} (engine: {})", summary(enter_mid), summary(enter_mid_eng));
            println!("  enter para-end:      {} (engine: {})", summary(enter_end), summary(enter_end_eng));
            println!("  backspace para-start:{} (engine: {})", summary(bs_start), summary(bs_start_eng));
            println!("  delete para-end:     {} (engine: {})", summary(del_end), summary(del_end_eng));
            println!("  delete sel in-para:  {} (engine: {})", summary(del_sel_in), summary(del_sel_in_eng));
            println!("  delete sel cross:    {} (engine: {})", summary(del_sel_cross), summary(del_sel_cross_eng));
            println!("  paste one line:      {} (engine: {})", summary(paste_line), summary(paste_line_eng));
            println!("  first key Word-file: {} (engine: {})", summary(first_key), summary(first_key_eng));
            println!("  undo (mixed):        {} (engine: {})", summary(undos), summary(undos_eng));
            println!("  export:              {export_ms:.1} ms");
        }
    }
}

/// Page view's frames over a long table (review finding 5 on ENG-9525): 1200
/// rows of 8 cells over 49 pages, with the caret in it. Each frame lays
/// out the rows of the pages it builds, not the whole table per page.
#[::core::prelude::v1::test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn long_table_cost() {
    let bytes = docx(&table_body(1200, 8, 1), "");
    let mut app = test_app();
    let mut window = open_view(&mut app, &bytes, size(px(1180.), px(820.)));
    window.update(|v, _, _| {
        v.mode = ViewMode::Page;
        v.set_zoom(1.0);
    });
    for _ in 0..200 {
        draw(&mut app, &window);
        if window.read(|v, _| v.sheet.slots.iter().all(|s| s.height.is_some())) {
            break;
        }
    }
    let pages = window.read(|v, _| v.page.plan.pages.len());
    let copies = |window: &TestAppWindow<WordView>| window.read(|v, _| v.painted.borrow().values().map(|p| p.copies.len()).sum::<usize>());
    let frames = |app: &mut TestApp, window: &mut TestAppWindow<WordView>| {
        let times: Vec<f64> = (0..20).map(|_| ms(draw(app, window))).collect();
        (summary(times), copies(window))
    };
    scroll_to(&mut window, 0.0);
    let (top, at_top) = frames(&mut app, &mut window);
    // The caret in row 600, the view still at the top: a click there, then a scroll back up.
    window.update(|v, _, _| {
        let id = v.editor.rich().tables[0].rows[600].cells[0].paragraph_ids[0].clone();
        v.editor.set_caret(markie_office::model::TextPosition { paragraph_id: id, offset: 3 }, false);
    });
    let (caret, with_caret) = frames(&mut app, &mut window);
    // A swipe down the table with the caret in it.
    let height = content_height(&mut window);
    let mut swipe = Vec::new();
    for i in 0..60 {
        scroll_to(&mut window, (height / 2.0) + i as f32 * 40.0);
        swipe.push(ms(draw(&mut app, &window)));
    }
    println!(
        "long table, {pages} pages: frame at the top {top} ({at_top} text layouts), caret in row 600 {caret} ({with_caret} text layouts), swipe in the middle {}",
        summary(swipe)
    );
}

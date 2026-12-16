//! Word's text looks, drawn headless with the real CoreText text system
//! (ENG-9524): character spacing, scale and kerning, inline pictures, note
//! marks and notes, nested tables, drop caps and right-to-left lines, from
//! the Word fidelity corpus (`rust/scripts/word-fidelity/corpus.py`). A
//! child of `view`, so it reaches the view's own state.

use gpui_kit::*;
use markie_office::model::{Block, TextEffect, TextPosition};
use markie_office::zip::{ZipEntry, write_zip};

use super::frame_tests::{draw, open_view, test_app};
use super::{FlowObject, FlowStroke, WordView, effect_copies, word_underline};
use crate::layout::PX_PER_POINT;

type Window = TestAppWindow<WordView>;

fn corpus(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../markie-office/tests/fixtures/word-fidelity").join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// A corpus file with every block drawn, at zoom 1 in a tall window.
fn drawn(app: &mut TestApp, name: &str) -> Window {
    opened(app, &corpus(name))
}

fn paragraph(window: &Window, starts: &str) -> String {
    window.read(|v, _| v.editor.rich().paragraphs.iter().find(|p| p.text.starts_with(starts)).map(|p| p.id.clone())).unwrap_or_else(|| panic!("a paragraph starting {starts:?}"))
}

fn caret_x(window: &Window, id: &str, index: usize) -> f32 {
    window.read(|v, _| f32::from(v.painted.borrow().get(id).unwrap_or_else(|| panic!("{id} is drawn")).layout().caret(index).0.x))
}

fn bounds(window: &Window, id: &str) -> Option<Bounds<Pixels>> {
    window.read(|v, _| v.painted.borrow().get(id).map(|p| p.layout().bounds()))
}

/// How wide bytes `from..to` of a paragraph are drawn.
fn span(window: &Window, id: &str, from: usize, to: usize) -> f32 {
    caret_x(window, id, to) - caret_x(window, id, from)
}

/// A document of our own: `body` on a letter page with inch margins, every
/// block drawn at zoom 1.
fn open_body(app: &mut TestApp, body: &str) -> Window {
    let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    let document = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {w}><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#);
    let types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let bytes = write_zip(&[ZipEntry::new("[Content_Types].xml", types), ZipEntry::new("_rels/.rels", rels), ZipEntry::new("word/document.xml", document)], Default::default()).unwrap();
    opened(app, &bytes)
}

fn opened(app: &mut TestApp, bytes: &[u8]) -> Window {
    let mut window = open_view(app, bytes, size(px(1000.), px(1400.)));
    window.update(|v, _, _| {
        v.draw_all = true;
        v.set_zoom(1.0);
    });
    for _ in 0..4 {
        draw(app, &window);
    }
    window
}

#[::core::prelude::v1::test]
fn word_kerns_only_runs_whose_file_asks_for_it() {
    let mut app = test_app();
    let window = drawn(&mut app, "31-character-spacing.docx");
    // "AVATAR WAVE Tokyo" at 14 pt: kerned by `w:kern` 14 pt, and not kerned.
    let kerned = span(&window, &paragraph(&window, "AVATAR WAVE Tokyo: kerned"), 0, 17);
    let plain = span(&window, &paragraph(&window, "AVATAR WAVE Tokyo: not kerned"), 0, 17);
    assert!(plain > kerned + 2.0, "kerned {kerned}, not kerned {plain}");
}

#[::core::prelude::v1::test]
fn character_spacing_is_added_after_every_character() {
    let mut app = test_app();
    let window = drawn(&mut app, "31-character-spacing.docx");
    let id = paragraph(&window, "Expanded 1 pt");
    // "Expanded 1 pt" at 1 pt a character and "expanded 3 pt" at 3 pt: 13 characters, 26 pt apart.
    let one = span(&window, &id, 0, 13);
    let three = span(&window, &id, 15, 28);
    let expected = 26.0 * PX_PER_POINT;
    assert!(((three - one) - expected).abs() < 3.0, "1 pt {one}, 3 pt {three}, expected {expected} more");
}

#[::core::prelude::v1::test]
fn scaled_characters_are_as_wide_as_their_scale() {
    let mut app = test_app();
    let window = drawn(&mut app, "31-character-spacing.docx");
    let id = paragraph(&window, "Scaled 50%");
    let wide = span(&window, &id, 49, 60) / span(&window, &id, 35, 46);
    assert!((1.30..1.37).contains(&wide), "200% against 150%: {wide}");
    let narrow = span(&window, &id, 0, 10) / span(&window, &id, 13, 23);
    assert!((0.58..0.70).contains(&narrow), "50% against 80%: {narrow}");
}

#[::core::prelude::v1::test]
fn inline_pictures_sit_in_the_line() {
    let mut app = test_app();
    let window = drawn(&mut app, "35-pictures-baseline.docx");
    let id = paragraph(&window, "A logo ");
    // The 0.2 inch logo sits between "A logo " and " mid-sentence".
    let logo = 0.2 * 72.0 * PX_PER_POINT;
    let gap = span(&window, &id, 6, 7);
    assert!(gap > logo, "the space and the logo take {gap} px, the logo alone {logo}");
    // A 0.4 inch picture opens the next paragraph: its line is at least as tall.
    let tall = paragraph(&window, " A taller picture");
    let height = f32::from(bounds(&window, &tall).unwrap().size.height);
    assert!(height >= 0.4 * 72.0 * PX_PER_POINT, "the line is {height} px tall");
    // No picture is drawn above its paragraph: they are all in lines.
    window.read(|v, _| assert!(v.editor.rich().images.iter().all(|i| i.inline_offset.is_some())));
}

/// A picture wider than its line is drawn as wide as the line, its shape
/// kept, and two pictures side by side wrap as Word wraps them: a line breaks
/// on either side of a picture. Both in a paragraph about 90 px wide.
#[::core::prelude::v1::test]
fn inline_pictures_shrink_to_their_line_and_wrap() {
    // Corpus file 29's parts and its logo, under a body of our own.
    let mut entries = markie_office::zip::read_zip(&corpus("35-pictures-baseline.docx"), Default::default()).unwrap();
    let picture = |id: u32, cx: u64, cy: u64| {
        format!(
            r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{id}" name="Picture {id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Picture {id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId9"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
        )
    };
    let narrow = r#"<w:pPr><w:ind w:left="4000" w:right="4000"/></w:pPr>"#;
    // 6.5 by 1 inch, and two 0.8 inch squares with nothing between them.
    let wide = picture(1, 5_943_600, 914_400);
    let pair = format!("{}{}", picture(2, 731_520, 731_520), picture(3, 731_520, 731_520));
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body><w:p>{narrow}<w:r><w:t xml:space="preserve">Wide </w:t></w:r>{wide}</w:p><w:p>{narrow}<w:r><w:t xml:space="preserve">Pair </w:t></w:r>{pair}</w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
    );
    let main = entries.iter_mut().find(|e| e.name == "word/document.xml").unwrap();
    *main = ZipEntry::new("word/document.xml", document);
    let bytes = write_zip(&entries, Default::default()).unwrap();
    let mut app = test_app();
    let window = opened(&mut app, &bytes);
    let boxes = |id: &str| window.read(|v, _| v.painted.borrow().get(id).unwrap_or_else(|| panic!("{id} is drawn")).layout().box_bounds());
    let id = paragraph(&window, "Wide");
    let line = bounds(&window, &id).unwrap();
    assert!(line.size.width < px(120.), "the paragraph is narrow: {line:?}");
    let wide = boxes(&id)[0].expect("the wide picture is drawn");
    assert!(wide.right() <= line.right() + px(0.5), "the picture {wide:?} stays in its line {line:?}");
    let shape = f32::from(wide.size.width) / f32::from(wide.size.height);
    assert!((shape - 6.5).abs() < 0.05, "it keeps its shape: {shape}");
    let id = paragraph(&window, "Pair");
    let pair = boxes(&id);
    let (first, second) = (pair[0].expect("the first is drawn"), pair[1].expect("the second is drawn"));
    assert!(second.top() >= first.bottom() - px(0.5), "the second {second:?} wraps below the first {first:?}");
    assert!(second.right() <= bounds(&window, &id).unwrap().right() + px(0.5), "and stays in its line");
    // iOS's selection rectangles stay in the paragraph too.
    for id in [paragraph(&window, "Wide"), paragraph(&window, "Pair")] {
        let edge = bounds(&window, &id).unwrap().right() + px(0.5);
        let rects = window.read(|v, _| {
            let len = v.editor.paragraph(&id).unwrap().text.len();
            v.painted.borrow().get(&id).unwrap().layout().selection_rects(0..len)
        });
        assert!(!rects.is_empty() && rects.iter().all(|r| r.right() <= edge), "{id}: {rects:?} within {edge:?}");
    }
}

#[::core::prelude::v1::test]
fn note_marks_are_drawn_in_the_text_and_notes_at_the_end() {
    let mut app = test_app();
    let mut window = drawn(&mut app, "34-footnotes-endnotes.docx");
    // Continuous view: Page view sets footnotes at their page's foot (page_tests.rs).
    window.update(|v, _, _| v.mode = crate::view::ViewMode::Continuous);
    for _ in 0..4 {
        draw(&mut app, &window);
    }
    let body = paragraph(&window, "The awnings arrive in March");
    let marks = window.update(|v, _, cx| {
        let colors = v.page_colors(cx);
        let p = v.editor.paragraph(&body).unwrap().clone();
        v.flow_objects(&p, &colors).0.into_iter().filter_map(|o| if let FlowObject::Label { at, text, .. } = o { Some((at, text.to_string())) } else { None }).collect::<Vec<_>>()
    });
    assert_eq!(marks, vec![(27, "1".to_string()), (55, "i".to_string())]);
    // Every note's paragraphs are drawn below the body, footnotes first.
    let (notes, last_body) = window.read(|v, _| {
        let doc = v.editor.rich();
        let notes: Vec<String> = doc.notes.iter().flat_map(|n| n.paragraph_ids.clone()).collect();
        let last = doc.blocks.iter().rev().find_map(|b| if let Block::Paragraph(id) = b { Some(id.clone()) } else { None }).unwrap();
        (notes, last)
    });
    assert_eq!(notes.len(), 5);
    let bottom = bounds(&window, &last_body).unwrap().bottom();
    let mut above = bottom;
    for id in &notes {
        let b = bounds(&window, id).unwrap_or_else(|| panic!("note {id} is drawn"));
        assert!(b.top() >= above, "note {id} is below what comes before it");
        above = b.top();
    }
}

#[::core::prelude::v1::test]
fn tables_in_table_cells_are_drawn() {
    let mut app = test_app();
    let window = drawn(&mut app, "33-nested-tables.docx");
    let cells: Vec<String> = window.read(|v, _| v.editor.rich().tables.iter().flat_map(|t| t.rows.iter().flat_map(|r| r.cells.iter().flat_map(|c| c.paragraph_ids.clone()))).collect());
    let nested = window.read(|v, _| v.editor.rich().tables.len());
    assert_eq!(nested, 6);
    for id in &cells {
        assert!(bounds(&window, id).is_some(), "cell paragraph {id} is drawn");
    }
}

#[::core::prelude::v1::test]
fn a_drop_cap_is_drawn_beside_the_first_lines_of_the_next_paragraph() {
    let mut app = test_app();
    let window = drawn(&mut app, "36-drop-caps.docx");
    let cap = window.read(|v, _| v.editor.rich().paragraphs.iter().find(|p| p.text == "T").map(|p| p.id.clone())).unwrap();
    let next = paragraph(&window, "he harbor committee");
    let left = f32::from(bounds(&window, &next).unwrap().left());
    assert!(caret_x(&window, &next, 0) - left > 15.0, "the first line starts beside the letter");
    // The letter's own paragraph is laid out where the letter is drawn, so
    // its caret, selection and marked text show and a click finds it.
    let letter = bounds(&window, &cap).expect("the drop cap's own paragraph is drawn");
    let next_top = bounds(&window, &next).unwrap().top();
    assert!(letter.left() >= bounds(&window, &next).unwrap().left() - px(1.), "the letter is in the column");
    // Layout rounds the letter's box out to whole pixels.
    assert!(f32::from(letter.right()) <= caret_x(&window, &next, 0) + 1.0, "the letter {letter:?} is left of the first line at {}", caret_x(&window, &next, 0));
    assert!(letter.top() >= next_top - px(1.) && letter.size.height > px(30.), "the letter is as tall as its lines: {letter:?}");
    let after = caret_x(&window, &cap, 1);
    assert!(after > f32::from(letter.left()) + 10.0 && after <= caret_x(&window, &next, 0), "the caret after the letter, at {after}");
    let hit = window.read(|v, _| v.hit(letter.center()));
    assert_eq!(hit.map(|h| h.paragraph_id), Some(cap.clone()), "a click on the letter lands in its paragraph");
    // Left from the start of the next paragraph puts the caret after the letter, where it is drawn.
    let mut window = window;
    let caret = window.update(|v, _, _| {
        v.editor.set_caret(TextPosition { paragraph_id: cap.clone(), offset: 1 }, false);
        v.caret_window_point()
    });
    let (at, _) = caret.expect("the caret in the letter's paragraph is drawn");
    assert!(letter.contains(&point(at.x - px(1.), at.y + px(1.))), "the caret {at:?} is at the letter {letter:?}");
    // iOS draws a selection and its handles from these rectangles.
    let rects = window.read(|v, _| v.painted.borrow().get(&cap).unwrap().layout().selection_rects(0..1));
    assert!(rects.len() == 1 && letter.contains(&rects[0].center()), "the letter's selection {rects:?} is on the letter {letter:?}");
    // A letter in the margin leaves the text where it is.
    let margin = paragraph(&window, "ost of the notes");
    let left = f32::from(bounds(&window, &margin).unwrap().left());
    assert!((caret_x(&window, &margin, 0) - left).abs() < 1.0, "the text keeps its place beside a margin letter");
}

#[::core::prelude::v1::test]
fn right_to_left_paragraphs_start_at_the_right() {
    let mut app = test_app();
    let window = drawn(&mut app, "37-bar-tabs-rtl.docx");
    for starts in ["שוק האביב נפתח", "سوق الربيع"] {
        let id = paragraph(&window, starts);
        let b = bounds(&window, &id).unwrap();
        assert!(caret_x(&window, &id, 0) > f32::from(b.center().x), "{starts} starts right of the middle");
    }
    // The space after a right-to-left word falls on its left, toward the next
    // word, so the last two words are as far apart as two in the middle. Both
    // gaps end at the left of a word starting with ה, so its width cancels out.
    let line = "שוק האביב נפתח בשבת בבוקר ליד השער הצפוני.";
    let id = paragraph(&window, line);
    let xs = window.read(|v, _| v.painted.borrow().get(&id).unwrap().layout().glyph_xs());
    let x = |byte: usize| f32::from(xs.iter().find(|g| g.0 == byte).unwrap_or_else(|| panic!("a glyph for byte {byte}")).1);
    let (lid, shaar, last) = (line.find("ליד").unwrap(), line.find("השער").unwrap(), line.find("הצפוני").unwrap());
    let before_last = x(shaar + "השע".len()) - x(last);
    let in_middle = x(lid + "לי".len()) - x(shaar);
    assert!((before_last - in_middle).abs() < 1.0, "the last gap {before_last} matches a middle one {in_middle}");
    // The first word's letters end at the line's right edge, not a space short of it.
    let edge = f32::from(bounds(&window, &id).unwrap().right());
    let first_right = xs.iter().filter(|g| g.0 < "שוק".len()).map(|g| f32::from(g.1)).fold(f32::MIN, f32::max);
    assert!(first_right < edge && edge - first_right < 12.0, "the first word's last letter starts {first_right}, the edge is {edge}");
}

/// Hebrew words a little wider than their line, in right-to-left paragraphs
/// and left-to-right ones, as in a narrow table cell. GPUI's split of a
/// shaped line assumes its glyphs are in byte order: cutting such a word in
/// its first half overflowed and panicked. The word now runs past the line's
/// end instead.
#[::core::prelude::v1::test]
fn a_right_to_left_word_wider_than_its_line_is_drawn() {
    let letters: Vec<char> = "אבגדהוזחטיכלמנסעפצקרשת".chars().collect();
    let words: Vec<String> = (2..40).map(|n| letters.iter().cycle().take(n).collect()).collect();
    // Indents leave a line under 30 points wide.
    let narrow = r#"<w:ind w:left="4000" w:right="4800"/>"#;
    let mut body = String::new();
    for word in &words {
        body.push_str(&format!(r#"<w:p><w:pPr><w:bidi/>{narrow}</w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>{word}</w:t></w:r></w:p>"#));
        body.push_str(&format!(r#"<w:p><w:pPr>{narrow}</w:pPr><w:r><w:t xml:space="preserve">A {word} B</w:t></w:r></w:p>"#));
    }
    let mut app = test_app();
    let window = open_body(&mut app, &body);
    for word in &words {
        for starts in [word.clone(), format!("A {word} ")] {
            let id = paragraph(&window, &starts);
            assert!(bounds(&window, &id).is_some(), "{starts} is drawn");
        }
    }
}

/// Latin words a little wider than their line inside the controls that run
/// text right to left (an override, an embedding, an isolate, a mark): their
/// glyphs come back against byte order as Hebrew's do, so they take the same
/// path and are never cut.
#[::core::prelude::v1::test]
fn words_inside_right_to_left_controls_wider_than_their_line_are_drawn() {
    let letters: Vec<char> = "abcdefghijklmnopqrstuvwxyz".chars().collect();
    let words: Vec<String> = (2..40).map(|n| letters.iter().cycle().take(n).collect()).collect();
    let narrow = r#"<w:ind w:left="4000" w:right="4800"/>"#;
    let mut body = String::new();
    let mut starts = Vec::new();
    for control in ['\u{202E}', '\u{202B}', '\u{2067}', '\u{200F}'] {
        for word in &words {
            let text = format!("{control}{word}");
            body.push_str(&format!(r#"<w:p><w:pPr>{narrow}</w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#));
            starts.push(text);
        }
    }
    let mut app = test_app();
    let window = open_body(&mut app, &body);
    for text in &starts {
        let id = paragraph(&window, text);
        assert!(bounds(&window, &id).is_some(), "{text:?} is drawn");
    }
}

/// An underline runs under every word of a right-to-left line: the words
/// are drawn against byte order, so joining them in byte order put each
/// stroke's end left of its start, and nothing was drawn.
#[::core::prelude::v1::test]
fn underlines_run_under_right_to_left_words() {
    let hebrew = "שוק האביב נפתח בשבת";
    let body = format!(
        r#"<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/><w:u w:val="single"/></w:rPr><w:t>{hebrew}</w:t></w:r></w:p><w:p><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>Spring market opens</w:t></w:r></w:p>"#
    );
    let mut app = test_app();
    let window = open_body(&mut app, &body);
    for starts in [hebrew, "Spring market opens"] {
        let id = paragraph(&window, starts);
        let (strokes, xs) = window.read(|v, _| {
            let painted = v.painted.borrow();
            let layout = painted.get(&id).unwrap().layout();
            (layout.underlines(), layout.glyph_xs())
        });
        let left = xs.iter().map(|g| f32::from(g.1)).fold(f32::MAX, f32::min);
        let right = xs.iter().map(|g| f32::from(g.1)).fold(f32::MIN, f32::max);
        assert_eq!(strokes.len(), 1, "{starts}: one stroke under the words, not {strokes:?}");
        let (from, to) = (f32::from(strokes[0].0), f32::from(strokes[0].1));
        assert!(from <= left + 1.0 && to >= right + 4.0, "{starts}: the stroke {from}..{to} runs under the glyphs from {left} to past {right}");
    }
}

#[::core::prelude::v1::test]
fn word_underline_kinds() {
    let red = hsla(0., 1., 0.5, 1.);
    assert_eq!(word_underline("none", red), None);
    let double = word_underline("double", red).unwrap();
    assert!(double.double && !double.heavy && double.stroke == FlowStroke::Solid);
    let heavy = word_underline("dashLongHeavy", red).unwrap();
    assert!(heavy.heavy && heavy.stroke == FlowStroke::LongDash);
    assert!(word_underline("words", red).unwrap().words);
    assert_eq!(word_underline("wavyDouble", red).unwrap().stroke, FlowStroke::Wavy);
    // A kind Word may add later is still a line.
    assert_eq!(word_underline("somethingNew", red).unwrap().stroke, FlowStroke::Solid);
}

#[::core::prelude::v1::test]
fn text_effects_draw_copies_as_libreoffice_does() {
    let paper = hsla(0., 0., 1., 1.);
    let size = px(16.);
    let mut ink = black();
    let outline = effect_copies(TextEffect::Outline, &mut ink, paper, size);
    assert_eq!((outline.len(), ink), (8, paper), "eight copies around, filled with the paper");
    let mut ink = black();
    let shadow = effect_copies(TextEffect::Shadow, &mut ink, paper, size);
    assert_eq!(ink, black());
    assert!(shadow[0].offset.x > px(0.) && shadow[0].offset.y > px(0.) && shadow[0].color.l > 0.5, "a light shadow down and right");
    let mut ink = black();
    let emboss = effect_copies(TextEffect::Emboss, &mut ink, paper, size);
    assert_eq!((ink, emboss[0].color), (paper, black()), "black text turns to the paper over a black copy");
    let mut ink = black();
    let imprint = effect_copies(TextEffect::Imprint, &mut ink, paper, size);
    assert!(imprint[0].offset.x < px(0.), "engraved text's copy is up and left");
}

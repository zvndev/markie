//! The Word fidelity corpus (rust/scripts/word-fidelity/corpus.py): made-up
//! files, one or more per Word feature. Every file opens and saves its
//! original bytes, and the display-only looks Word draws are read from them.
#[path = "common/docx_fixture.rs"]
mod docx_fixture;
use docx_fixture::*;
use std::path::PathBuf;

fn corpus_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/word-fidelity")
}
fn corpus(name: &str) -> (DocxDocument, Vec<u8>) {
    let bytes = std::fs::read(corpus_dir().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    (open(&bytes), bytes)
}
fn run<'a>(d: &'a DocxDocument, text: &str) -> &'a Run {
    d.paragraphs.iter().flat_map(|p| p.runs.iter()).find(|r| r.text == text).unwrap_or_else(|| panic!("no run {text:?}"))
}
fn paragraph<'a>(d: &'a DocxDocument, starts: &str) -> &'a Paragraph {
    d.paragraphs.iter().find(|p| p.text.starts_with(starts)).unwrap_or_else(|| panic!("no paragraph {starts:?}"))
}
fn markers(d: &DocxDocument, starts: &str) -> Vec<String> {
    d.paragraphs.iter().filter(|p| p.text.starts_with(starts)).map(|p| p.display.marker.as_ref().map_or(String::new(), |m| m.text.clone())).collect()
}

#[test]
fn every_corpus_file_opens_and_saves_its_original_bytes() {
    let mut names: Vec<PathBuf> = std::fs::read_dir(corpus_dir()).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "docx")).collect();
    names.sort();
    assert!(names.len() >= 41, "{} corpus files", names.len());
    for path in names {
        let bytes = std::fs::read(&path).unwrap();
        let d = open(&bytes);
        assert!(!d.paragraphs.is_empty(), "{path:?}");
        assert_eq!(export(&d), bytes, "{path:?}");
        assert_eq!(export(&reopen(&d)), bytes, "{path:?}");
    }
}

#[test]
fn resolves_word_theme_fonts_under_an_english_theme_font_lang() {
    let (d, _) = corpus("01b-styles-word2013.docx");
    let heading = d.paragraphs.iter().find(|p| p.style_id.as_deref() == Some("Heading1")).unwrap();
    assert_eq!(heading.runs[0].resolved_style.as_ref().unwrap().font_family.as_deref(), Some("Calibri Light"));
    let body = d.paragraphs.iter().find(|p| p.style_id.is_none() && !p.runs.is_empty()).unwrap();
    assert_eq!(body.runs[0].resolved_style.as_ref().unwrap().font_family.as_deref(), Some("Calibri"));
    let (d, _) = corpus("01c-styles-word2023.docx");
    let body = d.paragraphs.iter().find(|p| p.style_id.is_none() && !p.runs.is_empty()).unwrap();
    assert_eq!(body.runs[0].resolved_style.as_ref().unwrap().font_family.as_deref(), Some("Aptos"));
}

#[test]
fn reads_run_looks() {
    let (d, _) = corpus("04-run-looks.docx");
    assert!(run(&d, "Strikethrough").display.strike);
    assert!(run(&d, "double strikethrough").display.double_strike);
    assert_eq!(run(&d, "yellow").display.background.as_deref(), Some("FFFF00"));
    assert_eq!(run(&d, "light gray").display.background.as_deref(), Some("C0C0C0"));
    assert_eq!(run(&d, "D9E2F3 fill").display.background.as_deref(), Some("D9E2F3"));
    let water = d.paragraphs.iter().find(|p| p.text.starts_with("Water is H")).unwrap();
    assert_eq!(water.runs[1].display.vertical, Some(VerticalAlign::Subscript));
    assert_eq!(water.runs[3].display.vertical, Some(VerticalAlign::Superscript));
    assert_eq!(run(&d, "6 pt").display.raise_points, 6.0);
    assert_eq!(run(&d, "4 pt").display.raise_points, -4.0);
    assert!(run(&d, "Small Caps Text").display.small_caps);
    assert!(run(&d, "all caps text").display.caps);
    assert!(run(&d, " THIS SHOULD NOT SHOW").display.hidden);
    assert_eq!(run(&d, "white on dark shading").display.background.as_deref(), Some("2F5496"));
    assert_eq!(run(&d, "Bold ").display, RunDisplay::default());
}

#[test]
fn reads_paragraph_indents() {
    let (d, _) = corpus("05-indents-alignment.docx");
    let indents: Vec<Option<Indent>> = d.paragraphs.iter().skip(1).take(4).map(|p| p.display.indent).collect();
    assert_eq!(indents[0], Some(Indent { left_points: 36.0, right_points: 0.0, first_line_points: 0.0 }));
    assert_eq!(indents[1], Some(Indent { left_points: 36.0, right_points: 72.0, first_line_points: 0.0 }));
    assert_eq!(indents[2], Some(Indent { left_points: 0.0, right_points: 0.0, first_line_points: 36.0 }));
    assert_eq!(indents[3], Some(Indent { left_points: 72.0, right_points: 0.0, first_line_points: -72.0 }));
}

#[test]
fn reads_paragraph_borders_and_shading() {
    let (d, _) = corpus("08-borders-shading.docx");
    let boxed = paragraph(&d, "A boxed paragraph");
    let top = boxed.display.borders.top.as_ref().unwrap();
    assert_eq!((top.width_points, top.space_points, top.color.as_deref()), (1.0, 4.0, Some("4472C4")));
    assert!(boxed.display.borders.left.is_some() && boxed.display.borders.right.is_some() && boxed.display.borders.bottom.is_some());
    assert_eq!(paragraph(&d, "A shaded callout").display.shading.as_deref(), Some("FFF2CC"));
    let rule = paragraph(&d, "A rule under").display.borders.clone();
    assert!(rule.top.is_none() && rule.bottom.as_ref().is_some_and(|b| b.color.is_none()));
    let double = paragraph(&d, "Double and dotted").display.borders.clone();
    assert_eq!(double.top.unwrap().style, BorderStyle::Double);
    assert_eq!(double.bottom.unwrap().style, BorderStyle::Dotted);
    assert!(paragraph(&d, "Two bordered paragraphs").display.borders.between.is_some());
}

#[test]
fn reads_contextual_spacing_and_exact_line_heights() {
    let (d, _) = corpus("07-line-spacing.docx");
    assert!(paragraph(&d, "List Paragraph with contextual spacing, one").display.contextual_spacing);
    assert_eq!(paragraph(&d, "exactly 12 pt").display.line, Some(LineRule::Exact(12.0)));
    assert_eq!(paragraph(&d, "at least 24 pt").display.line, Some(LineRule::AtLeast(24.0)));
    assert_eq!(paragraph(&d, "double").display.line, None);
}

#[test]
fn writes_list_markers_in_the_list_format() {
    let (d, _) = corpus("09-numbering.docx");
    assert_eq!(markers(&d, "Outline level"), ["1.", "2.", "a.", "b.", "i.", "ii."]);
    assert_eq!(markers(&d, "Legal style"), ["1.", "1.1.", "1.1.1.", "1.2."]);
    assert_eq!(markers(&d, "Article"), ["Article I.", "Article II."]);
    assert_eq!(markers(&d, "Parenthesized letter"), ["(a)", "(b)"]);
    assert_eq!(markers(&d, "Capital letter"), ["A)", "B)"]);
    assert_eq!(markers(&d, "Zero padded"), ["01.", "02."]);
    assert_eq!(markers(&d, "Starts at five"), ["5."]);
    assert_eq!(markers(&d, "Then six"), ["6."]);
    assert_eq!(markers(&d, "Ordinal"), ["1st", "2nd"]);
    assert_eq!(markers(&d, "A bullet"), ["\u{2022}"]);
    // A list paragraph takes the list level's indents.
    let item = paragraph(&d, "A long numbered item");
    assert_eq!(item.display.indent, Some(Indent { left_points: 36.0, right_points: 0.0, first_line_points: -18.0 }));
}

#[test]
fn reads_table_grids_borders_and_style_shading() {
    let (d, _) = corpus("10-tables-basic.docx");
    let grid = &d.tables[0];
    assert_eq!(grid.display.grid_points, [86.4, 259.2, 122.4]);
    let header = &grid.rows[0].cells[0].display;
    assert_eq!(header.shading.as_deref(), Some("D9D9D9"));
    assert!(header.borders.top.is_some() && header.borders.left.is_some());
    let plain = &d.tables[1];
    assert!(plain.rows[0].cells[0].display.borders.is_empty());
    assert_eq!(plain.display.cell_margins_points, [5.75, 11.5, 5.75, 11.5]);

    let (d, _) = corpus("11-table-styles.docx");
    let styled = &d.tables[0];
    // Grid Table 4 Accent 1: an accent header row with white bold text, banded rows, a total row.
    let head = &styled.rows[0].cells[1];
    assert_eq!(head.display.shading.as_deref(), Some("4472C4"));
    let head_run = d.paragraph(&head.paragraph_ids[0]).unwrap().runs[0].resolved_style.clone().unwrap();
    assert_eq!((head_run.bold, head_run.color.as_deref().map(str::to_ascii_uppercase).as_deref()), (Some(true), Some("FFFFFF")));
    let band1 = styled.rows[1].cells[1].display.shading.clone();
    let band2 = styled.rows[2].cells[1].display.shading.clone();
    assert!(band1.is_some() && band2.is_none(), "{band1:?} {band2:?}");
    // Table Grid cells drop Normal's space after, as Word draws them.
    let cell = d.paragraph(&d.tables[1].rows[1].cells[0].paragraph_ids[0]).unwrap();
    assert_eq!(cell.spacing_after_points, Some(0.0));
}

#[test]
fn shows_blocks_inside_content_controls() {
    let (d, _) = corpus("21-table-of-contents.docx");
    let contents = paragraph(&d, "Contents");
    assert!(d.blocks.iter().any(|b| matches!(b, Block::Paragraph(id) if *id == contents.id)));
    assert!(contents.locked);
    assert_eq!(d.locked, [LockedContent::TableOfContents]);
}

#[test]
fn shows_floating_pictures_instead_of_dropping_every_picture() {
    let (d, bytes) = corpus("18-pictures-floating.docx");
    assert_eq!(d.locked, [LockedContent::Picture]);
    assert!(d.images.len() >= 2, "{} pictures", d.images.len());
    for picture in &d.images {
        assert!(d.paragraph(&picture.paragraph_id).is_some());
        assert!(!get_docx_image_bytes(&d, &picture.id).unwrap().is_empty());
    }
    assert_eq!(export(&d), bytes);
    // Inline pictures in an editable file keep their editing identities.
    let (inline, _) = corpus("17-pictures-inline.docx");
    assert!(!inline.images.is_empty() && inline.images.iter().all(|i| !i.id.starts_with("view-")));
}

#[test]
fn reads_tab_stops_and_leaders() {
    use markie_office::model::{TabAlign, TabLeader, TabStop};
    let (d, _) = corpus("06-tabs-breaks.docx");
    let stop = |position_points: f64, align: TabAlign, leader: Option<TabLeader>| TabStop { position_points, align, leader };
    let mixed = &paragraph(&d, "Left\tCenter").display;
    assert_eq!(
        mixed.tabs,
        vec![stop(72.0, TabAlign::Left, None), stop(234.0, TabAlign::Center, None), stop(360.0, TabAlign::Right, None), stop(432.0, TabAlign::Decimal, None)]
    );
    assert_eq!(mixed.default_tab_points, 36.0);
    assert_eq!(paragraph(&d, "Introduction\t").display.tabs, vec![stop(468.0, TabAlign::Right, Some(TabLeader::Dot))]);
    assert_eq!(paragraph(&d, "Chapter One").display.tabs, vec![stop(468.0, TabAlign::Right, Some(TabLeader::Hyphen))]);
    assert_eq!(paragraph(&d, "Signature").display.tabs, vec![stop(468.0, TabAlign::Right, Some(TabLeader::Underscore))]);
    // A paragraph with no stops of its own keeps only the default interval.
    assert!(paragraph(&d, "06: tabs").display.tabs.is_empty());
}

/// The text of a text box's paragraphs, in order.
fn box_text(d: &DocxDocument, shape: &DrawnShape) -> Vec<String> {
    let text = shape.text.as_ref().expect("a text box");
    text.blocks.iter().map(|b| if let Block::Paragraph(id) = b { d.paragraph(id).expect("a box paragraph").text.clone() } else { "<table>".into() }).collect()
}
fn solid(rgb: &str) -> Option<ShapeFill> {
    Some(ShapeFill::Solid(ShapeColor { rgb: rgb.into(), alpha: 1.0 }))
}
fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn draws_a_text_box_once_and_locks_it() {
    // Word writes the box in mc:Choice and again in mc:Fallback.
    let (d, bytes) = corpus("20-text-box.docx");
    // The box's paragraphs are its own blocks, not text in the paragraph that holds it.
    let host = paragraph(&d, "The harbor committee");
    assert!(!host.text.contains("At a glance"), "{:?}", host.text);
    assert!(host.text.ends_with("if the weather holds."));
    assert_eq!(d.floats.len(), 1);
    let float = &d.floats[0];
    assert_eq!(float.paragraph_id, host.id);
    assert_eq!(box_text(&d, &float.shapes[0]), ["At a glance", "Stalls: 63", "Lights: 25", "Benches: 19"]);
    // The fallback copy's paragraphs are not shown.
    assert_eq!(d.paragraphs.iter().filter(|p| p.text == "Stalls: 63").count(), 1);
    // Right-aligned in the column, 2 by 1.4 inches, with its fill and outline.
    let page = &d.page_layout;
    assert!(near(float.left_points + float.width_points, page.width_points - page.margin_right_points));
    assert!(near(float.width_points, 144.0) && near(float.height_points, 100.8));
    assert_eq!((float.wrap, float.top, float.behind_text), (FloatWrap::Square, FloatTop::Paragraph(0.0), false));
    assert_eq!(float.shapes[0].fill, solid("deeaf6"));
    assert_eq!(float.shapes[0].line.as_ref().map(|l| (l.color.rgb.as_str(), l.width_points)), Some(("5b9bd5", 0.75)));
    assert_eq!(d.locked, [LockedContent::TextBox]);
    assert_eq!(export(&d), bytes);
}

#[test]
fn draws_text_boxes_with_paragraphs_of_their_own() {
    let (d, bytes) = corpus("25-text-box-paragraphs.docx");
    assert_eq!(d.floats.len(), 2);
    let tinted = &d.floats[0].shapes[0];
    assert_eq!(box_text(&d, tinted), ["Opening day", "Saturday 3 April, from eight in the morning.", "Bring a bag: the stalls will not hand out plastic."]);
    let text = tinted.text.as_ref().unwrap();
    assert_eq!(text.anchor, TextAnchor::Middle);
    assert_eq!(text.insets_points, [7.2, 3.6, 7.2, 3.6]);
    // Accent 1 of the Office 2013 theme, lighter 80%, as Word draws it.
    assert_eq!(tinted.fill, solid("dae3f3"));
    assert_eq!(tinted.line.as_ref().map(|l| (l.color.rgb.as_str(), l.width_points)), Some(("4472c4", 1.5)));
    assert_eq!(d.paragraphs.iter().filter(|p| p.text.contains("Opening day")).count(), 1);
    // A text box as Word 2007 writes it: VML only, against the right margin.
    let older = &d.floats[1];
    assert_eq!(box_text(&d, &older.shapes[0]), ["Note", "The fish counters move to the north aisle this year.", "Ask at the office for a map."]);
    assert_eq!(older.shapes[0].fill, solid("fff2cc"));
    assert_eq!(older.shapes[0].line.as_ref().map(|l| (l.color.rgb.as_str(), l.width_points)), Some(("bf9000", 1.0)));
    let page = &d.page_layout;
    assert!(near(older.left_points + older.width_points, page.width_points - page.margin_right_points));
    assert_eq!((older.wrap, older.top), (FloatWrap::Square, FloatTop::Paragraph(6.0)));
    assert_eq!(d.locked, [LockedContent::TextBox]);
    assert_eq!(export(&d), bytes);
}

#[test]
fn draws_shapes_groups_and_inline_shapes() {
    let (d, bytes) = corpus("26-shapes.docx");
    assert_eq!(d.floats.len(), 7, "{:#?}", d.floats.iter().map(|f| &f.id).collect::<Vec<_>>());
    let first = &d.floats[0].shapes[0];
    assert!(first.rectangle);
    let Some(ShapeFill::Gradient { angle_degrees, stops }) = &first.fill else { panic!("{:?}", first.fill) };
    assert_eq!(*angle_degrees, 90.0);
    assert_eq!(stops.iter().map(|(at, c)| (*at, c.rgb.as_str())).collect::<Vec<_>>(), [(0.0, "4472c4"), (1.0, "5b9bd5")]);
    assert!(first.line.is_none());
    // A rounded rectangle's corners are curves; a pentagon arrow has five corners.
    let rounded = &d.floats[1].shapes[0];
    assert!(!rounded.rectangle && rounded.paths[0].steps.iter().any(|s| matches!(s, PathStep::Cubic(_))));
    assert_eq!(rounded.line.as_ref().map(|l| l.color.rgb.as_str()), Some("ae5a21"));
    let arrow = &d.floats[3].shapes[0];
    assert_eq!(arrow.paths[0].steps.len(), 6);
    // The dashed rule is a line with no height.
    let rule = &d.floats[4];
    assert_eq!(rule.height_points, 0.0);
    assert!(rule.shapes[0].line.as_ref().is_some_and(|l| l.dashed && l.width_points == 2.0));
    assert!(!rule.shapes[0].paths[0].filled);
    // A group maps its own child space onto its box: 2 by 1 inches from 4000 by 2000.
    let group = &d.floats[5];
    assert_eq!(group.shapes.len(), 3);
    let wave = &group.shapes[1];
    assert!(near(wave.top_points, 43.2) && near(wave.height_points, 28.8) && near(wave.width_points, 144.0));
    assert!(wave.paths[0].steps.iter().any(|s| matches!(s, PathStep::Cubic(_))));
    assert_eq!(box_text(&d, &group.shapes[2]), ["Group"]);
    // An inline shape sits in its own line, at the column's edge.
    let star = &d.floats[6];
    assert!(star.inline && star.wrap == FloatWrap::TopAndBottom);
    assert!(near(star.left_points, d.page_layout.margin_left_points));
    assert_eq!(star.shapes[0].paths[0].steps.len(), 11);
    assert_eq!(d.locked, [LockedContent::TextBox, LockedContent::Shape]);
    assert_eq!(export(&d), bytes);
}

#[test]
fn a_cover_page_of_boxes_and_shapes_reads_as_a_cover() {
    let (d, bytes) = corpus("27-cover-page.docx");
    assert_eq!(d.floats.len(), 8);
    let anchor = &d.floats[0].paragraph_id;
    assert!(d.floats[..7].iter().all(|f| &f.paragraph_id == anchor && matches!(f.top, FloatTop::Page(_))));
    // The cover's paragraph is a body block, inside its content control, and holds no box text.
    assert!(d.blocks.iter().any(|b| matches!(b, Block::Paragraph(id) if id == anchor)));
    assert_eq!(d.paragraph(anchor).unwrap().text, "");
    // The band fills the page's width, behind the text.
    let band = &d.floats[0];
    assert!(band.behind_text && near(band.width_points, d.page_layout.width_points) && band.top == FloatTop::Page(0.0));
    assert_eq!(band.shapes[0].fill, solid("4472c4"));
    let heading = &d.floats[2];
    assert_eq!(heading.top, FloatTop::Page(115.2));
    assert!(near(heading.left_points, d.page_layout.margin_left_points));
    assert_eq!(box_text(&d, &heading.shapes[0]), ["Harbor Lane", "Spring Market Plan", "Stalls, lights and the budget for the 2027 season"]);
    assert_eq!(heading.shapes[0].text.as_ref().unwrap().anchor, TextAnchor::Bottom);
    assert!(heading.shapes[0].fill.is_none() && heading.shapes[0].line.is_none());
    // The dots line up against the right margin.
    let dots = &d.floats[4];
    assert!(near(dots.left_points + dots.width_points, d.page_layout.width_points - d.page_layout.margin_right_points));
    assert_eq!(dots.shapes.len(), 3);
    assert!(d.floats[6].shapes[0].text.as_ref().unwrap().grows);
    // A line break in a box leaves the strict break reader out (the file is
    // read-only), and the cover's page break is still shown, in its own
    // break-only paragraph after the cover, not in the box.
    assert_eq!(box_text(&d, &d.floats[6].shapes[0])[0], "Prepared by the market committee\nJordan Reyes, market coordinator");
    assert_eq!(d.page_breaks.len(), 1);
    let page_break = &d.page_breaks[0];
    let after_cover = d.blocks.iter().position(|b| matches!(b, Block::Paragraph(id) if id == anchor)).unwrap() + 1;
    assert!(matches!(&d.blocks[after_cover], Block::Paragraph(id) if *id == page_break.paragraph_id));
    let run = d.paragraph(&page_break.paragraph_id).unwrap().runs.iter().find(|r| r.id == page_break.run_id).unwrap();
    assert_eq!(run.page_breaks.len(), 1);
    // The tab on the second page is placed against that page.
    let tab = &d.floats[7];
    assert_eq!(tab.top, FloatTop::Page(28.8));
    assert_eq!(box_text(&d, &tab.shapes[0]), ["Plan"]);
    assert_eq!(d.paragraph(&tab.paragraph_id).unwrap().text, "Overview");
    assert_eq!(d.locked, [LockedContent::CoverPage, LockedContent::TextBox]);
    assert_eq!(export(&d), bytes);
}

#[test]
fn floating_pictures_draw_in_front_of_and_behind_the_text() {
    let (d, bytes) = corpus("28-pictures-front-behind.docx");
    assert_eq!(d.floats.len(), 3);
    assert_eq!(d.images.len(), 3);
    for float in &d.floats {
        let id = float.shapes[0].picture_id.as_ref().expect("a picture");
        assert!(d.images.iter().any(|i| &i.id == id));
        assert!(!get_docx_image_bytes(&d, id).unwrap().is_empty());
    }
    let (front, behind, left) = (&d.floats[0], &d.floats[1], &d.floats[2]);
    assert!(!front.behind_text && front.wrap == FloatWrap::None);
    assert!(behind.behind_text && behind.top == FloatTop::Page(288.0));
    assert!(near(behind.left_points, (d.page_layout.width_points - behind.width_points) / 2.0));
    assert!(near(left.left_points, d.page_layout.margin_left_points) && left.wrap == FloatWrap::Square);
    // The older floating file's picture behind the text is drawn too now.
    let (older, _) = corpus("18-pictures-floating.docx");
    assert_eq!((older.images.len(), older.floats.len()), (3, 3));
    assert!(older.floats.iter().any(|f| f.behind_text));
    // Inline pictures alone are no floating objects.
    let (inline, _) = corpus("17-pictures-inline.docx");
    assert!(inline.floats.is_empty() && inline.can_edit);
    assert_eq!(d.locked, [LockedContent::Picture]);
    assert_eq!(export(&d), bytes);
}

#[test]
fn a_chart_draws_the_fallback_picture_the_file_carries() {
    let (d, bytes) = corpus("29-chart-fallback.docx");
    let chart = d.images.iter().find(|i| i.alt_text == "A made-up bar chart, as a picture").expect("the fallback picture");
    assert!(near(chart.width_points, 288.0) && near(chart.height_points, 144.0));
    assert!(!get_docx_image_bytes(&d, &chart.id).unwrap().is_empty());
    // An older VML picture is an inline picture, drawn in its line.
    let logo = d.images.iter().find(|i| i.id != chart.id).expect("the VML picture");
    assert!(near(logo.width_points, 72.0));
    assert!(d.floats.is_empty());
    // Both are named for what the reader sees: a picture.
    assert_eq!(d.locked, [LockedContent::Picture]);
    assert_eq!(export(&d), bytes);
}

#[test]
fn a_word_2007_text_box_is_drawn_in_a_file_with_no_drawingml_shapes() {
    // The file's only DrawingML is an editable inline picture, so the picture
    // reader finds nothing amiss; the box's text was shown nowhere.
    let (d, bytes) = corpus("30-vml-text-box.docx");
    assert_eq!(d.locked, [LockedContent::TextBox]);
    let host = paragraph(&d, "The treasurer read the figures twice");
    assert!(!host.text.contains("Market hours"), "{:?}", host.text);
    assert_eq!(d.floats.len(), 1);
    let float = &d.floats[0];
    assert_eq!(float.paragraph_id, host.id);
    assert_eq!(box_text(&d, &float.shapes[0]), ["Market hours", "Saturdays, eight until one.", "Closed on the first Saturday of May."]);
    // Right-aligned in the margins, 180 by 76 points, with its fill.
    let page = &d.page_layout;
    assert!(near(float.left_points + float.width_points, page.width_points - page.margin_right_points));
    assert!(near(float.width_points, 180.0) && near(float.height_points, 76.0));
    assert_eq!(float.shapes[0].fill, solid("deeaf6"));
    // The inline picture is still shown, and its identity finds its bytes.
    assert_eq!(d.images.len(), 1);
    assert!(!get_docx_image_bytes(&d, &d.images[0].id).unwrap().is_empty());
    assert_eq!(export(&d), bytes);
}

#[test]
fn a_table_styles_header_row_and_first_column_do_not_cancel_bold() {
    // Grid Table 4 sets bold in its header row, first column and total row; a corner cell is in two.
    let (d, _) = corpus("11-table-styles.docx");
    let bold = |text: &str| run(&d, text).resolved_style.as_ref().and_then(|s| s.bold);
    assert_eq!(bold("Lane"), Some(true));
    assert_eq!(bold("Stalls"), Some(true));
    assert_eq!(bold("North"), Some(true));
    assert_eq!(bold("Total"), Some(true));
    assert_eq!(bold("14"), None);
}

#[test]
fn a_table_of_contents_entry_in_the_hyperlink_style_is_drawn_plain() {
    let (d, _) = corpus("21-table-of-contents.docx");
    assert_eq!(paragraph(&d, "Overview\t").style_id.as_deref(), Some("TOC1"));
    // The entry's run is in the Hyperlink style, which Word does not draw in a table of contents.
    let in_toc = d.paragraphs.iter().filter(|p| p.style_id.as_deref() == Some("TOC1")).flat_map(|p| p.runs.iter()).find(|r| r.text == "Overview").unwrap();
    assert!(in_toc.display.plain_link);
    assert_eq!(in_toc.resolved_style.as_ref().and_then(|s| s.color.as_deref()).map(str::to_ascii_lowercase).as_deref(), Some("0563c1"));
    // The heading it points to is not a link.
    let heading = d.paragraphs.iter().find(|p| p.style_id.as_deref() == Some("Heading1") && p.text == "Overview").unwrap();
    assert!(!heading.runs[0].display.plain_link);
}

#[test]
fn reads_the_rules_where_a_page_breaks() {
    let (d, _) = corpus("40-pages-keep-rules.docx");
    let heading = paragraph(&d, "Section 1");
    assert!(heading.display.keep_next && heading.display.keep_lines, "headings keep with the next paragraph");
    assert!(paragraph(&d, "This paragraph keeps its lines together").display.keep_lines);
    assert!(paragraph(&d, "Widow control is off").display.widows_allowed);
    assert!(!paragraph(&d, "The committee").display.widows_allowed, "widow control is on by default");
    assert!(paragraph(&d, "Stall fees by lane").display.page_break_before);
    let fees = d.tables.iter().find(|t| t.rows.len() > 50).unwrap();
    assert_eq!(fees.display.header_rows, 1);
    assert_eq!(d.tables.iter().filter(|t| t.display.header_rows > 0).count(), 1);
}

#[test]
fn reads_headers_and_footers_for_first_odd_and_even_pages() {
    let (d, _) = corpus("41-headers-odd-even.docx");
    let pages = &d.pages;
    assert!(pages.even_and_odd);
    assert_eq!(pages.sections.len(), 2);
    let (body, appendix) = (&pages.sections[0], &pages.sections[1]);
    assert!(body.title_page && !appendix.title_page);
    assert_eq!(body.end, d.blocks.iter().position(|b| matches!(b, Block::Paragraph(id) if d.paragraph(id).unwrap().text.is_empty())).unwrap() + 1);
    assert_eq!(appendix.end, d.blocks.len());
    assert_eq!((appendix.number_start, appendix.number_format.as_deref()), (Some(1), Some("lowerRoman")));
    let text = |story: Option<usize>| -> String {
        let story = &pages.stories[story.expect("a story")];
        story.paragraphs.iter().map(|p| p.text.clone()).collect::<Vec<_>>().join("|")
    };
    assert!(text(body.headers.first).contains("Harbor Lane Cooperative"));
    assert!(text(body.headers.default).contains("Odd page"));
    assert!(text(body.headers.even).starts_with("Even page"));
    assert_eq!(body.footers.first, None, "a title page with no first footer has an empty footer");
    // The appendix names its own default header and footer and keeps the body's even ones, as Word does.
    assert_ne!(appendix.headers.default, body.headers.default);
    assert_eq!(appendix.headers.even, body.headers.even);
    assert_eq!(appendix.footers.even, body.footers.even);
    let head = &pages.stories[appendix.headers.default.unwrap()];
    assert_eq!(head.tables.len(), 1, "the appendix header is a table");
    assert!(head.paragraph(&head.tables[0].rows[0].cells[1].paragraph_ids[0]).unwrap().text.contains("Appendix"));
    // Page number fields are found in the footers, and their cached results stay as the run text.
    let foot = &pages.stories[body.footers.default.unwrap()];
    let kinds: Vec<PageField> = foot.fields.iter().map(|(_, f)| *f).collect();
    assert_eq!(kinds, [PageField::Page, PageField::NumPages]);
    let appendix_foot = &pages.stories[appendix.footers.default.unwrap()];
    assert_eq!(appendix_foot.fields.iter().map(|(_, f)| *f).collect::<Vec<_>>(), [PageField::Page, PageField::SectionPages]);
    // Headers and footers stay out of the body's paragraphs, so edits and find never reach them.
    assert!(!d.paragraphs.iter().any(|p| p.text.contains("Odd page")));
    assert_eq!(format_page_number(4, Some("lowerRoman")), "iv");
}

#[test]
fn reads_each_sections_own_paper_and_columns() {
    let (d, _) = corpus("42-landscape-columns.docx");
    let sections = &d.pages.sections;
    assert_eq!(sections.len(), 4);
    assert_eq!(sections[0].layout.orientation, Orientation::Portrait);
    assert_eq!((sections[1].layout.width_points, sections[1].layout.height_points), (792.0, 612.0));
    assert_eq!(sections[1].layout.orientation, Orientation::Landscape);
    assert_eq!(sections[2].layout.orientation, Orientation::Portrait);
    assert_eq!(sections[3].start, SectionStart::Continuous);
    assert_eq!((sections[3].columns.count, sections[3].columns.space_points, sections[3].columns.separator), (3, 21.6, true));
    assert!(sections.windows(2).all(|w| w[0].end < w[1].end));
    assert_eq!(sections[3].end, d.blocks.len());
}

#[test]
fn reads_a_watermark_a_page_border_and_a_page_color() {
    let (d, _) = corpus("43-watermark-border-color.docx");
    assert_eq!(d.pages.color.as_deref(), Some("FFF8E5"));
    let section = &d.pages.sections[0];
    let borders = section.borders.as_ref().expect("page borders");
    let top = borders.borders.top.as_ref().unwrap();
    // A double line of 0.75 pt draws 2.25 pt wide: two lines and the gap between them.
    assert_eq!((top.style, top.width_points, top.space_points, top.color.as_deref()), (BorderStyle::Double, 2.25, 24.0, Some("2F5496")));
    assert!(!borders.from_text);
    let header = &d.pages.stories[section.headers.default.unwrap()];
    let mark = header.watermark.as_ref().expect("a watermark");
    assert_eq!(mark.text, "DRAFT");
    assert_eq!((mark.color.as_deref(), mark.opacity, mark.rotation), (Some("C0C0C0"), 0.5, 315.0));
    assert_eq!((mark.width_points, mark.height_points), (412.4, 247.45));
    assert_eq!(mark.font_family.as_deref(), Some("Calibri"));
}

// ---- Word fidelity phase 2, lane R (ENG-9524) ----

#[test]
fn reads_character_spacing_scale_and_kerning() {
    let (d, _) = corpus("31-character-spacing.docx");
    let kerned = d.paragraphs.iter().find(|p| p.text.contains("kerned at 14 pt")).unwrap();
    assert_eq!(kerned.runs[0].display.kern_points, Some(14.0));
    let plain = d.paragraphs.iter().find(|p| p.text.contains("not kerned")).unwrap();
    assert_eq!(plain.runs[0].display.kern_points, None);
    assert_eq!(run(&d, "Expanded 1 pt").display.spacing_points, 1.0);
    assert_eq!(run(&d, ", expanded 3 pt").display.spacing_points, 3.0);
    assert_eq!(run(&d, "condensed 0.5 pt").display.spacing_points, -0.5);
    assert_eq!(run(&d, "Scaled 50%").display.scale_percent, Some(50.0));
    assert_eq!(run(&d, "scaled 200%").display.scale_percent, Some(200.0));
    assert_eq!(run(&d, " | normal | ").display.scale_percent, None);
    // Word 2013's Title style tightens by half a point and kerns at 14 pt.
    let title = d.paragraphs.iter().find(|p| p.style_id.as_deref() == Some("Title")).unwrap();
    assert_eq!(title.runs[0].display.spacing_points, -0.5);
    assert_eq!(title.runs[0].display.kern_points, Some(14.0));
}

#[test]
fn reads_underline_colors_and_text_effects() {
    let (d, _) = corpus("32-underlines-effects.docx");
    assert_eq!(run(&d, "red single").display.underline_color.as_deref(), Some("FF0000"));
    assert_eq!(run(&d, "accent 1 double").display.underline_color.as_deref(), Some("4472C4"));
    assert_eq!(run(&d, "accent 1 double").resolved_style.as_ref().unwrap().underline.as_deref(), Some("double"));
    assert_eq!(run(&d, "wavyHeavy style").resolved_style.as_ref().unwrap().underline.as_deref(), Some("wavyHeavy"));
    assert_eq!(run(&d, "Outline").display.effect, Some(TextEffect::Outline));
    assert_eq!(run(&d, "Shadow").display.effect, Some(TextEffect::Shadow));
    assert_eq!(run(&d, "Both").display.effect, Some(TextEffect::OutlineShadow));
    assert_eq!(run(&d, "Emboss").display.effect, Some(TextEffect::Emboss));
    assert_eq!(run(&d, "Engrave").display.effect, Some(TextEffect::Imprint));
    assert_eq!(run(&d, "Underlines: ").display.effect, None);
}

#[test]
fn reads_nested_tables_into_their_cells() {
    let (d, _) = corpus("33-nested-tables.docx");
    assert_eq!(d.locked, [LockedContent::Table]);
    assert_eq!(d.tables.iter().map(|t| t.locked).collect::<Vec<_>>(), [false, true, true, true, false, true], "only the nested ones");
    let body: Vec<&str> = d.blocks.iter().filter_map(|b| if let Block::Table(id) = b { Some(id.as_str()) } else { None }).collect();
    assert_eq!(body.len(), 2, "two body tables");
    // Each body table, then the tables nested in it: 2 + 2 levels in the form, 1 in the second.
    assert_eq!(d.tables.len(), 6);
    let form = d.tables.iter().find(|t| t.id == body[0]).unwrap();
    let contact = &form.rows[1].cells[1];
    let kinds: Vec<bool> = contact.blocks.iter().map(|b| matches!(b, Block::Table(_))).collect();
    assert_eq!(kinds, vec![false, true, false], "paragraph, table, paragraph");
    let Block::Table(inner) = &contact.blocks[1] else { unreachable!() };
    let inner = d.tables.iter().find(|t| &t.id == inner).unwrap();
    let text = |pid: &String| d.paragraph(pid).unwrap().text.clone();
    assert_eq!(text(&inner.rows[0].cells[1].paragraph_ids[0]), "Jordan Reyes");
    // The cell's own paragraphs stay its paragraph ids.
    assert_eq!(contact.paragraph_ids.len(), 2);
    // A cell with paragraphs only lists no blocks.
    assert!(form.rows[1].cells[0].blocks.is_empty());
    // Two levels deep: the stalls cell holds a table whose cell holds another.
    let stalls = &form.rows[2].cells[1];
    let Some(Block::Table(level2)) = stalls.blocks.iter().find(|b| matches!(b, Block::Table(_))) else { panic!("no level 2") };
    let level2 = d.tables.iter().find(|t| &t.id == level2).unwrap();
    assert!(level2.rows[0].cells[1].blocks.iter().any(|b| matches!(b, Block::Table(_))));
}

#[test]
fn numbers_footnote_and_endnote_marks_and_reads_the_notes() {
    let (d, _) = corpus("34-footnotes-endnotes.docx");
    let marks: Vec<String> = d.paragraphs.iter().filter(|p| !p.id.starts_with("note~")).flat_map(|p| p.runs.iter()).filter_map(|r| r.display.note_mark.clone()).collect();
    assert_eq!(marks, ["1", "i", "2", "ii", "3"]);
    let kinds: Vec<(NoteKind, &str)> = d.notes.iter().map(|n| (n.kind, n.mark.as_str())).collect();
    assert_eq!(kinds, [(NoteKind::Footnote, "1"), (NoteKind::Footnote, "2"), (NoteKind::Footnote, "3"), (NoteKind::Endnote, "i"), (NoteKind::Endnote, "ii")]);
    let first = d.paragraph(&d.notes[0].paragraph_ids[0]).unwrap();
    assert_eq!(first.text, " The supplier confirmed the date by letter.");
    assert_eq!(first.style_id.as_deref(), Some("FootnoteText"));
    // The note opens with its own number, in the reference style.
    assert_eq!(first.runs[0].display.note_mark.as_deref(), Some("1"));
    assert_eq!(first.runs[0].display.vertical, Some(VerticalAlign::Superscript));
    // Notes are in no body block, and are not edited.
    assert!(!d.blocks.iter().any(|b| matches!(b, Block::Paragraph(id) if id.starts_with("note~"))));
    assert_eq!(d.locked, [LockedContent::Note]);
    assert!(first.locked);
    let (d, _) = corpus("19-footnotes.docx");
    assert_eq!(d.notes.len(), 2);
}

/// Page view sets a footnote at the foot of the page its mark is on: each
/// note knows the body paragraph and the byte its first mark is drawn at.
#[test]
fn each_note_knows_where_its_mark_sits_in_the_body() {
    let (d, _) = corpus("34-footnotes-endnotes.docx");
    for note in &d.notes {
        let at = note.reference.as_ref().unwrap_or_else(|| panic!("note {} has no reference", note.mark));
        let paragraph = d.paragraph(&at.paragraph_id).unwrap();
        assert!(!paragraph.id.starts_with("note~"));
        // The mark's run starts at that byte.
        let mut offset = 0;
        let run = paragraph.runs.iter().find(|r| {
            let here = offset == at.offset && r.display.note_mark.as_deref() == Some(note.mark.as_str());
            offset += r.text.len();
            here
        });
        assert!(run.is_some(), "mark {} at {} in {:?}", note.mark, at.offset, paragraph.text);
    }
    // The notes are in the order of their marks, so the paragraphs follow the body's.
    let body: Vec<&str> = d.paragraphs.iter().map(|p| p.id.as_str()).collect();
    let footnotes: Vec<usize> = d.notes.iter().filter(|n| n.kind == NoteKind::Footnote).map(|n| body.iter().position(|id| *id == n.reference.as_ref().unwrap().paragraph_id).unwrap()).collect();
    assert!(footnotes.is_sorted(), "{footnotes:?}");
}

/// A file may ask notes to start at any number. Counting on from the
/// largest overflowed, and letters at a huge number built a mark hundreds of
/// megabytes long; the start is held to 32767.
#[test]
fn a_huge_note_start_number_is_held_to_one_a_mark_can_show() {
    let bytes = std::fs::read(corpus_dir().join("34-footnotes-endnotes.docx")).unwrap();
    let mut entries = read_zip(&bytes, DEFAULT_ZIP_LIMITS).unwrap();
    let huge = u32::MAX;
    change_xml(&mut entries, "word/document.xml", |xml| {
        xml.replace(
            "<w:sectPr>",
            &format!(r#"<w:sectPr><w:footnotePr><w:numStart w:val="{huge}"/></w:footnotePr><w:endnotePr><w:numFmt w:val="lowerLetter"/><w:numStart w:val="{huge}"/></w:endnotePr>"#),
        )
    });
    let d = open(&write_zip(&entries, DEFAULT_ZIP_LIMITS).unwrap());
    let footnotes: Vec<&str> = d.notes.iter().filter(|n| n.kind == NoteKind::Footnote).map(|n| n.mark.as_str()).collect();
    assert_eq!(footnotes, ["32767", "32768", "32769"]);
    let endnotes: Vec<&str> = d.notes.iter().filter(|n| n.kind == NoteKind::Endnote).map(|n| n.mark.as_str()).collect();
    assert_eq!(endnotes.len(), 2);
    assert!(endnotes.iter().all(|m| !m.is_empty() && m.len() < 2000 && m.chars().all(|c| c == 'g')), "letter marks stay short: {:?}", endnotes.iter().map(|m| m.len()).collect::<Vec<_>>());
}

#[test]
fn places_inline_pictures_at_their_run() {
    let (d, _) = corpus("35-pictures-baseline.docx");
    let line = paragraph(&d, "A logo ");
    let offsets: Vec<Option<usize>> = d.images.iter().filter(|i| i.paragraph_id == line.id).map(|i| i.inline_offset).collect();
    let mid = "A logo ".len();
    let pair = "A logo  mid-sentence, then two in a row ".len();
    assert_eq!(offsets, vec![Some(mid), Some(pair), Some(pair)]);
    let opens = paragraph(&d, " A taller picture");
    assert_eq!(d.images.iter().find(|i| i.paragraph_id == opens.id).unwrap().inline_offset, Some(0));
    // A floating picture has no place in the text.
    let (d, _) = corpus("18-pictures-floating.docx");
    assert!(d.images.iter().all(|i| i.inline_offset.is_none()));
}

#[test]
fn reads_drop_caps_bar_tabs_and_right_to_left_paragraphs() {
    let (d, _) = corpus("36-drop-caps.docx");
    let t = d.paragraphs.iter().find(|p| p.text == "T").unwrap();
    assert_eq!(t.display.drop_cap, Some(DropCap { lines: 3, in_margin: false, gap_points: 0.0 }));
    let e = d.paragraphs.iter().find(|p| p.text == "E").unwrap();
    assert_eq!(e.display.drop_cap, Some(DropCap { lines: 2, in_margin: false, gap_points: 7.2 }));
    assert!(d.paragraphs.iter().find(|p| p.text == "M").unwrap().display.drop_cap.unwrap().in_margin);
    assert_eq!(paragraph(&d, "he harbor").display.drop_cap, None);
    let (d, _) = corpus("37-bar-tabs-rtl.docx");
    let lane = paragraph(&d, "Lane\t");
    assert_eq!(lane.display.bar_tabs, vec![144.0, 324.0]);
    assert_eq!(lane.display.tabs.len(), 2, "bar tabs are no stops");
    assert!(d.paragraphs.iter().filter(|p| p.display.right_to_left).count() == 3);
    assert!(!paragraph(&d, "A left-to-right").display.right_to_left);
}

/// A section may ask its pages to start at any number. Counting on from the
/// largest overflowed and panicked in a debug build; the start is held to
/// 32767, as note numbers are.
#[test]
fn a_huge_page_number_start_is_held_to_one_pages_can_count_on_from() {
    let bytes = std::fs::read(corpus_dir().join("41-headers-odd-even.docx")).unwrap();
    let mut entries = read_zip(&bytes, DEFAULT_ZIP_LIMITS).unwrap();
    change_xml(&mut entries, "word/document.xml", |xml| xml.replace(r#"<w:pgNumType w:fmt="lowerRoman" w:start="1"/>"#, &format!(r#"<w:pgNumType w:start="{}"/>"#, u32::MAX)));
    let d = open(&write_zip(&entries, DEFAULT_ZIP_LIMITS).unwrap());
    assert_eq!(d.pages.sections[1].number_start, Some(32767));
}

/// A file's column list can be any length. Word allows 45 columns, each at
/// least half an inch; thousands, or columns of no width, would lay the
/// section's text out a pixel wide.
#[test]
fn a_sections_column_list_is_held_to_words_45_columns_of_some_width() {
    let bytes = std::fs::read(corpus_dir().join("42-landscape-columns.docx")).unwrap();
    let mut entries = read_zip(&bytes, DEFAULT_ZIP_LIMITS).unwrap();
    let columns: String = (0..5000).map(|_| r#"<w:col w:w="0" w:space="0"/>"#).collect();
    change_xml(&mut entries, "word/document.xml", |xml| xml.replace(r#"<w:cols w:num="3" w:sep="1" w:space="432"/>"#, &format!(r#"<w:cols w:equalWidth="0">{columns}</w:cols>"#)));
    let d = open(&write_zip(&entries, DEFAULT_ZIP_LIMITS).unwrap());
    let columns = &d.pages.sections.last().unwrap().columns;
    assert_eq!((columns.count, columns.widths.len()), (45, 45));
    assert!(columns.widths.iter().all(|&(w, _)| w >= 36.0), "{:?}", &columns.widths[..3]);
}

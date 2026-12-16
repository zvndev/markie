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
    assert!(names.len() >= 28, "{} corpus files", names.len());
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
    assert!(!d.can_edit);
}

#[test]
fn shows_floating_pictures_read_only_instead_of_dropping_every_picture() {
    let (d, bytes) = corpus("18-pictures-floating.docx");
    assert!(!d.can_edit);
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

#[test]
fn draws_a_text_box_once_and_keeps_it_read_only() {
    // Word writes the box in mc:Choice and again in mc:Fallback.
    let (d, bytes) = corpus("20-text-box.docx");
    let host = paragraph(&d, "At a glance");
    assert_eq!(host.text.matches("At a glance").count(), 1, "{:?}", host.text);
    assert!(host.text.ends_with("if the weather holds."));
    assert!(!d.can_edit);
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

//! A part of a Word file Markie cannot edit is locked by itself: it is shown,
//! every edit leaves its bytes alone, and the text around it takes every edit
//! (ENG-9625). The random edits over the same files are in
//! docx_incremental_differential.rs.
#[path = "common/docx_fixture.rs"]
mod docx_fixture;
use docx_fixture::*;
use markie_office::docx::InPlaceRangeOutcome;

fn corpus(name: &str) -> (DocxDocument, Vec<u8>) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/word-fidelity").join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    (open(&bytes), bytes)
}
fn caret(paragraph: &str, offset: usize) -> TextRange {
    let at = TextPosition { paragraph_id: paragraph.into(), offset };
    TextRange { anchor: at.clone(), focus: at }
}
fn range_edit(d: &DocxDocument, range: &TextRange, text: &str) -> RangeEdit {
    replace_docx_range(d, range, text).unwrap_or_else(|e| panic!("{}", e.message))
}
/// The body paragraph that starts with `text`.
fn body<'a>(d: &'a DocxDocument, text: &str) -> &'a Paragraph {
    d.paragraphs.iter().find(|p| p.text.starts_with(text) && !p.locked).unwrap_or_else(|| panic!("no paragraph {text:?}"))
}

/// The files that opened read-only before, and what is locked in each.
const LOCKED: [(&str, &[LockedContent]); 14] = [
    ("04-run-looks.docx", &[LockedContent::HiddenText]),
    ("12-tables-merged-nested.docx", &[LockedContent::Table]),
    ("18-pictures-floating.docx", &[LockedContent::Picture]),
    ("19-footnotes.docx", &[LockedContent::Note]),
    ("20-text-box.docx", &[LockedContent::TextBox]),
    ("21-table-of-contents.docx", &[LockedContent::TableOfContents]),
    ("25-text-box-paragraphs.docx", &[LockedContent::TextBox]),
    ("26-shapes.docx", &[LockedContent::TextBox, LockedContent::Shape]),
    ("27-cover-page.docx", &[LockedContent::CoverPage, LockedContent::TextBox]),
    ("28-pictures-front-behind.docx", &[LockedContent::Picture]),
    ("29-chart-fallback.docx", &[LockedContent::Picture]),
    ("30-vml-text-box.docx", &[LockedContent::TextBox]),
    ("33-nested-tables.docx", &[LockedContent::Table]),
    ("34-footnotes-endnotes.docx", &[LockedContent::Note]),
];

#[test]
fn every_word_fixture_opens_editable_with_only_its_unsupported_part_locked() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/word-fidelity");
    let mut files = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if !name.ends_with(".docx") {
            continue;
        }
        files += 1;
        let (d, bytes) = corpus(&name);
        assert!(d.can_edit, "{name}: {:?}", d.diagnostics);
        assert!(d.diagnostics.iter().all(|x| x.severity != Severity::Warning), "{name}");
        let expected = LOCKED.iter().find(|(n, _)| *n == name).map_or(&[][..], |(_, kinds)| kinds);
        assert_eq!(d.locked, expected, "{name}");
        // The page color has no words of its own, and is the one other lock.
        assert_eq!(d.locked_source().unwrap().is_empty(), expected.is_empty() && name != "43-watermark-border-color.docx", "{name}");
        assert_eq!(export(&d), bytes, "{name}");
        // Everything outside the locks takes typing at its end and Enter at
        // its start: text with a tab in its run, a section break, a picture.
        for p in d.paragraphs.iter().filter(|p| !p.locked).take(12) {
            for (offset, text) in [(p.text.len(), "x"), (0, "\n")] {
                let edit = range_edit(&d, &caret(&p.id, offset), text);
                assert_eq!(edit.document.locked_source().unwrap(), d.locked_source().unwrap(), "{name}");
            }
        }
    }
    assert_eq!(files, 45);
}

#[test]
fn every_edit_works_around_a_footnote_mark_and_keeps_it() {
    let (d, bytes) = corpus("19-footnotes.docx");
    let marks = d.locked_source().unwrap();
    assert!(!marks.is_empty());
    let reference = d.notes[0].reference.clone().unwrap();
    let host = d.paragraph(&reference.paragraph_id).unwrap().clone();
    let (before, after) = host.text.split_at(reference.offset);
    let kept = |d: &DocxDocument| {
        assert_eq!(d.locked_source().unwrap(), marks);
        let saved = reopen(d);
        assert!(saved.can_edit);
        assert_eq!((saved.locked_source().unwrap(), saved.notes.len()), (marks.clone(), d.notes.len()));
        saved.notes[0].reference.clone().unwrap()
    };

    // Typing before the mark moves it along; typing after it does not.
    let mut typed = d.clone();
    let first = host.runs.iter().find(|r| r.can_edit).unwrap();
    typed.replace_text_in_place(&edit(&first.id, &format!("New {}", first.text))).unwrap().unwrap();
    assert_eq!(typed.notes[0].reference.as_ref().unwrap().offset, reference.offset + 4);
    assert_eq!(kept(&typed).offset, reference.offset + 4);

    // Enter at the mark: it stays at the end of the first line.
    let split = range_edit(&d, &caret(&host.id, reference.offset), "\n").document;
    assert_eq!(split.text, d.text.replacen(&host.text, &format!("{before}\n{after}"), 1));
    assert_eq!(kept(&split).offset, reference.offset);
    let index = split.paragraphs.iter().position(|p| p.id == host.id).unwrap();

    // Backspace at the start of the second line joins them again, and the text is as it was.
    let next = split.paragraphs[index + 1].id.clone();
    let seam = TextRange { anchor: TextPosition { paragraph_id: host.id.clone(), offset: reference.offset }, focus: TextPosition { paragraph_id: next, offset: 0 } };
    let joined = range_edit(&split, &seam, "").document;
    assert_eq!(joined.text, d.text);
    assert_eq!(kept(&joined).offset, reference.offset);

    // Deleting the words on both sides of it, but not the mark.
    let left = TextRange { anchor: TextPosition { paragraph_id: host.id.clone(), offset: 0 }, focus: TextPosition { paragraph_id: host.id.clone(), offset: reference.offset } };
    let cut = range_edit(&d, &left, "").document;
    assert_eq!(cut.paragraph(&host.id).unwrap().text, after);
    assert_eq!(kept(&cut).offset, 0);
    // A selection with the mark inside is refused, and nothing changes.
    if !after.is_empty() {
        let over = TextRange { anchor: TextPosition { paragraph_id: host.id.clone(), offset: reference.offset - 1 }, focus: TextPosition { paragraph_id: host.id.clone(), offset: reference.offset + 1 } };
        let refused = replace_docx_range(&d, &over, "").err().expect("the mark is in the selection");
        assert_eq!(refused.code, "locked-content");
    }
    assert_eq!(export(&d), bytes);
}

#[test]
fn text_typed_after_a_closing_mark_or_picture_goes_after_it() {
    // "…twice.¹" and the next sentence.
    let mark = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
    let bytes = fixture(|e| {
        docx_fixture::body(e, &format!(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Twice.</w:t></w:r>{mark}</w:p>"#));
        add_relationship(e, "footnotes", "footnotes.xml", "");
        e.push(ZipEntry::new("word/footnotes.xml", format!(r#"<w:footnotes xmlns:w="{W}"><w:footnote w:id="1"><w:p><w:r><w:t>A note.</w:t></w:r></w:p></w:footnote></w:footnotes>"#)));
        change_xml(e, "[Content_Types].xml", |x| x.replace("</Types>", r#"<Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/></Types>"#));
    });
    let mut d = open(&bytes);
    assert!(d.can_edit, "{:?}", d.diagnostics);
    let end = caret("p0", 6);
    // The in-place path leaves this to the rebuild.
    assert!(matches!(d.replace_range_in_place(&end, " Then").unwrap(), InPlaceRangeOutcome::Fallback));
    let typed = range_edit(&d, &end, " Then");
    assert_eq!((typed.document.paragraphs[0].text.as_str(), typed.selection.focus.offset), ("Twice. Then", 11));
    let expected = format!(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Twice.</w:t></w:r>{mark}<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> Then</w:t></w:r></w:p>"#);
    assert!(document_xml(&export(&typed.document)).contains(&expected), "{}", document_xml(&export(&typed.document)));
    assert_eq!(reopen(&typed.document).notes[0].reference.as_ref().unwrap().offset, 6);
}

#[test]
fn text_beside_a_text_box_or_a_floating_picture_takes_enter_and_backspace() {
    for (name, text) in [("20-text-box.docx", None), ("30-vml-text-box.docx", Some("The treasurer read the figures twice")), ("18-pictures-floating.docx", None), ("28-pictures-front-behind.docx", None)] {
        let (d, _) = corpus(name);
        let locks = d.locked_source().unwrap();
        let host_id = match text {
            Some(text) => body(&d, text).id.clone(),
            None if d.floats.is_empty() => panic!("{name}: no floats"),
            None => d.floats[0].paragraph_id.clone(),
        };
        let host = d.paragraph(&host_id).unwrap();
        let length = host.text.len();
        let middle = host.text[..length / 2].rfind(' ').unwrap_or(0);
        let boxes = |d: &DocxDocument| d.floats.iter().flat_map(|f| &f.shapes).filter_map(|s| s.text.clone()).flat_map(|t| t.blocks).filter_map(|b| if let Block::Paragraph(id) = b { Some(d.paragraph(&id).unwrap().text.clone()) } else { None }).collect::<Vec<_>>();
        for offset in [0, middle, length] {
            let split = range_edit(&d, &caret(&host_id, offset), "\n");
            let (doc, second) = (&split.document, &split.selection.focus.paragraph_id);
            assert_eq!(doc.locked_source().unwrap(), locks, "{name} at {offset}");
            assert_eq!((doc.paragraphs.len(), doc.floats.len()), (d.paragraphs.len() + 1, d.floats.len()), "{name} at {offset}");
            assert_eq!(boxes(doc), boxes(&d), "{name} at {offset}");
            let saved = reopen(doc);
            assert!(saved.can_edit && saved.floats.len() == d.floats.len(), "{name} at {offset}");
            let seam = TextRange { anchor: TextPosition { paragraph_id: host_id.clone(), offset }, focus: TextPosition { paragraph_id: second.clone(), offset: 0 } };
            let joined = range_edit(doc, &seam, "").document;
            assert_eq!(joined.paragraph(&host_id).map(|p| p.text.as_str()), Some(host.text.as_str()), "{name} at {offset}");
            assert_eq!(joined.locked_source().unwrap(), locks, "{name} at {offset}");
        }
    }
}

#[test]
fn locked_blocks_refuse_every_edit_and_the_text_around_them_does_not() {
    let (d, bytes) = corpus("21-table-of-contents.docx");
    let locks = d.locked_source().unwrap();
    let entry = d.paragraphs.iter().find(|p| p.locked && !p.text.is_empty()).expect("a line of the contents");
    for text in ["x", "", "\n"] {
        let range = TextRange { anchor: TextPosition { paragraph_id: entry.id.clone(), offset: 0 }, focus: TextPosition { paragraph_id: entry.id.clone(), offset: 1 } };
        assert!(replace_docx_range(&d, &range, text).is_err(), "{text:?}");
    }
    let refused = |op: Operation| assert!(apply_docx_operations(&d, &[op]).is_err());
    refused(Operation::DeleteParagraph { paragraph_id: entry.id.clone() });
    refused(Operation::ReplaceParagraph { paragraph_id: entry.id.clone(), text: "x".into() });
    refused(Operation::FormatParagraph { paragraph_id: entry.id.clone(), format: ParagraphFormat { alignment: Some(Some("right".into())), ..Default::default() } });
    refused(Operation::FormatRange { paragraph_id: entry.id.clone(), start: 0, end: 1, style: fmt(|f| f.bold = Some(Some(true))) });
    // Backspace at the start of the paragraph under the contents does not reach into it.
    let index = d.paragraphs.iter().rposition(|p| p.locked).unwrap();
    let (last, next) = (&d.paragraphs[index], &d.paragraphs[index + 1]);
    let seam = TextRange { anchor: TextPosition { paragraph_id: last.id.clone(), offset: last.text.len() }, focus: TextPosition { paragraph_id: next.id.clone(), offset: 0 } };
    assert!(replace_docx_range(&d, &seam, "").is_err());
    // That paragraph itself takes Enter at its start, which makes room under the contents.
    let room = range_edit(&d, &caret(&next.id, 0), "\n").document;
    assert_eq!(room.locked_source().unwrap(), locks);
    assert_eq!(room.paragraphs.len(), d.paragraphs.len() + 1);
    assert!(reopen(&room).can_edit);
    assert_eq!(export(&d), bytes);
}

//! Editing model tests against the real engine. No GPUI here.

use markie_office::model::{Format, ListKind, Orientation, RichDocument, TextPosition};
use markie_office::rich_document::{OfficeDocument, create_rich_document, export_rich_document, open_rich_document};

use crate::commands::{available_commands, is_available, menu_commands, paper_of, run_command};
use crate::editor::{Common, Outcome, Tool, WordEditor, paragraph_input, picture_operation};

fn word(text: &str) -> WordEditor {
    WordEditor::new(create_rich_document(Format::Docx, text).unwrap())
}

/// Save and reopen, as a second session would see the file.
fn reopen(editor: &WordEditor) -> OfficeDocument {
    let format = editor.rich().format;
    open_rich_document(format, &editor.export().unwrap()).unwrap()
}

fn texts(doc: &RichDocument) -> Vec<String> {
    doc.paragraphs.iter().map(|p| p.text.clone()).collect()
}

fn at(editor: &WordEditor, paragraph: usize, offset: usize) -> TextPosition {
    TextPosition { paragraph_id: editor.rich().paragraphs[paragraph].id.clone(), offset }
}

fn caret(editor: &mut WordEditor, paragraph: usize, offset: usize) {
    let position = at(editor, paragraph, offset);
    editor.set_caret(position, false);
}

fn select(editor: &mut WordEditor, from: (usize, usize), to: (usize, usize)) {
    let (a, b) = (at(editor, from.0, from.1), at(editor, to.0, to.1));
    editor.select(a, b);
}

/// A tiny valid RGBA PNG.
fn png(width: u32, height: u32) -> Vec<u8> {
    let chunk = |name: &[u8], data: &[u8]| {
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend(name);
        out.extend(data);
        let crc = markie_office::zip::zip_crc32(&out[4..]);
        out.extend(crc.to_be_bytes());
        out
    };
    let mut ihdr = width.to_be_bytes().to_vec();
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8u8, 6, 0, 0, 0]);
    let row = 1 + 4 * width as usize;
    let raw = vec![0u8; row * height as usize];
    let idat = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
    let mut out = vec![137u8, 80, 78, 71, 13, 10, 26, 10];
    out.extend(chunk(b"IHDR", &ihdr));
    out.extend(chunk(b"IDAT", &idat));
    out.extend(chunk(b"IEND", &[]));
    out
}

#[test]
fn an_untouched_document_saves_its_original_bytes() {
    for format in [Format::Docx, Format::Rtf, Format::Odt] {
        let original = export_rich_document(&create_rich_document(format, "Hello").unwrap()).unwrap();
        let mut editor = WordEditor::new(open_rich_document(format, &original).unwrap());
        assert_eq!(editor.export().unwrap(), original, "{format:?}");
        assert!(!editor.is_dirty(), "{format:?}");
        caret(&mut editor, 0, 5);
        assert!(editor.replace_selection("!"), "{format:?}");
        assert_eq!(texts(&reopen(&editor)), ["Hello!"], "{format:?}");
    }
}

#[test]
fn typing_edits_the_run_and_survives_a_save() {
    let mut editor = word("Hello world");
    caret(&mut editor, 0, 5);
    assert!(editor.replace_selection(","));
    assert_eq!(texts(editor.rich()), ["Hello, world"]);
    assert_eq!(editor.focus.offset, 6);
    assert!(editor.is_dirty());
    assert_eq!(texts(&reopen(&editor)), ["Hello, world"]);
}

#[test]
fn undo_back_to_the_start_saves_the_original_bytes_again() {
    let original = export_rich_document(&create_rich_document(Format::Docx, "Hello").unwrap()).unwrap();
    let mut editor = WordEditor::new(open_rich_document(Format::Docx, &original).unwrap());
    caret(&mut editor, 0, 5);
    editor.replace_selection("!");
    editor.replace_selection(" ");
    editor.replace_selection("a");
    editor.undo();
    assert_eq!(texts(editor.rich()), ["Hello! "]);
    editor.undo();
    assert!(!editor.is_dirty());
    assert_eq!(editor.export().unwrap(), original);
    editor.redo();
    assert_eq!(texts(editor.rich()), ["Hello! "]);
    assert!(editor.is_dirty());
    assert_eq!(editor.focus.offset, 7);
    editor.redo();
    assert_eq!(texts(editor.rich()), ["Hello! a"]);
    assert_eq!(editor.focus.offset, 8);
}

#[test]
fn saving_marks_clean_and_a_later_edit_marks_dirty() {
    let mut editor = word("Hi");
    caret(&mut editor, 0, 2);
    editor.replace_selection("!");
    editor.mark_saved();
    assert!(!editor.is_dirty());
    editor.undo();
    assert!(editor.is_dirty());
    editor.redo();
    assert!(!editor.is_dirty());
}

#[test]
fn backspace_and_delete_remove_whole_graphemes() {
    let mut editor = word("ae\u{301}b👍🏽c");
    caret(&mut editor, 0, 4);
    editor.backspace();
    assert_eq!(texts(editor.rich()), ["ab👍🏽c"]);
    assert_eq!(editor.focus.offset, 1);
    caret(&mut editor, 0, 2);
    editor.delete_forward();
    assert_eq!(texts(editor.rich()), ["abc"]);
}

#[test]
fn enter_splits_and_backspace_joins_word_paragraphs() {
    let mut editor = word("HelloWorld");
    caret(&mut editor, 0, 5);
    assert!(editor.split());
    assert_eq!(texts(editor.rich()), ["Hello", "World"]);
    assert_eq!(editor.focus, at(&editor, 1, 0));
    assert!(editor.backspace());
    assert_eq!(texts(editor.rich()), ["HelloWorld"]);
    assert_eq!(editor.focus.offset, 5);
    assert_eq!(texts(&reopen(&editor)), ["HelloWorld"]);
}

#[test]
fn delete_at_a_paragraph_end_joins_the_next() {
    let mut editor = word("One\nTwo");
    caret(&mut editor, 0, 3);
    assert!(editor.delete_forward());
    assert_eq!(texts(editor.rich()), ["OneTwo"]);
}

#[test]
fn cross_paragraph_selections_replace_as_one_edit() {
    let mut editor = word("Alpha\nBeta\nGamma");
    select(&mut editor, (0, 2), (2, 3));
    assert_eq!(editor.copy_text().as_deref(), Some("pha\nBeta\nGam"));
    assert!(editor.replace_selection("X"));
    assert_eq!(texts(editor.rich()), ["AlXma"]);
    assert_eq!(editor.focus.offset, 3);
    editor.undo();
    assert_eq!(texts(editor.rich()), ["Alpha", "Beta", "Gamma"]);
}

#[test]
fn multiline_paste_into_word_makes_paragraphs() {
    let mut editor = word("Start end");
    caret(&mut editor, 0, 6);
    assert!(editor.paste("one\r\ntwo\n"));
    assert_eq!(texts(editor.rich()), ["Start one", "two", "end"]);
}

#[test]
fn rtf_enter_splits_with_replace_and_insert() {
    let mut editor = WordEditor::new(create_rich_document(Format::Rtf, "HelloWorld").unwrap());
    caret(&mut editor, 0, 5);
    assert!(editor.split());
    assert_eq!(texts(editor.rich()), ["Hello", "World"]);
    assert_eq!(editor.focus, at(&editor, 1, 0));
    assert_eq!(texts(&reopen(&editor)), ["Hello", "World"]);
}

#[test]
fn rtf_refuses_cross_paragraph_edits_with_a_reason() {
    let mut editor = WordEditor::new(create_rich_document(Format::Rtf, "One\nTwo").unwrap());
    select(&mut editor, (0, 1), (1, 1));
    assert!(!editor.replace_selection(""));
    assert!(editor.error.as_deref().unwrap().contains("not applied"));
    assert_eq!(texts(editor.rich()), ["One", "Two"]);
}

#[test]
fn odt_typing_and_save_round_trip() {
    let mut editor = WordEditor::new(create_rich_document(Format::Odt, "Draft").unwrap());
    caret(&mut editor, 0, 5);
    editor.replace_selection(" two");
    assert_eq!(texts(&reopen(&editor)), ["Draft two"]);
}

#[test]
fn bold_toggles_a_selected_range_and_the_caret_run() {
    let mut editor = word("make this bold");
    select(&mut editor, (0, 5), (0, 9));
    assert!(editor.toggle_bold());
    assert_eq!(editor.selection_format().bold, Common::Value(true));
    let reopened = reopen(&editor);
    let bold: String = reopened.paragraphs[0].runs.iter().filter(|r| r.style.bold == Some(true)).map(|r| r.text.as_str()).collect();
    assert_eq!(bold, "this");
    // The selection survives so a second press turns it off.
    assert!(editor.toggle_bold());
    assert_eq!(editor.selection_format().bold, Common::Value(false));
}

#[test]
fn formatting_across_body_paragraphs_formats_each_part() {
    let mut editor = word("first\nsecond");
    select(&mut editor, (0, 2), (1, 3));
    assert!(editor.toggle_italic());
    let doc = reopen(&editor);
    let italic: Vec<String> = doc.paragraphs.iter().map(|p| p.runs.iter().filter(|r| r.style.italic == Some(true)).map(|r| r.text.clone()).collect()).collect();
    assert_eq!(italic, ["rst", "sec"]);
}

#[test]
fn headings_lists_and_alignment_change_the_paragraph() {
    let mut editor = word("Title\nItem");
    caret(&mut editor, 0, 0);
    assert_eq!(run_command(&mut editor, "format-heading-1"), Outcome::Done);
    assert_eq!(editor.rich().paragraphs[0].style_id.as_deref(), Some("Heading1"));
    caret(&mut editor, 1, 0);
    assert_eq!(run_command(&mut editor, "format-bullets"), Outcome::Done);
    assert_eq!(editor.rich().paragraphs[1].list_kind, Some(ListKind::Bullet));
    assert_eq!(run_command(&mut editor, "format-bullets"), Outcome::Done);
    assert_eq!(editor.rich().paragraphs[1].list_kind, None);
    assert_eq!(run_command(&mut editor, "format-align-center"), Outcome::Done);
    let doc = reopen(&editor);
    assert_eq!(doc.paragraphs[1].alignment.as_deref(), Some("center"));
    assert_eq!(doc.paragraphs[0].style_id.as_deref(), Some("Heading1"));
}

#[test]
fn page_breaks_insert_at_the_caret_and_add_a_paragraph_at_the_end() {
    let mut editor = word("Page one");
    caret(&mut editor, 0, 8);
    assert_eq!(run_command(&mut editor, "insert-page-break"), Outcome::Done);
    assert_eq!(editor.rich().page_breaks.len(), 1);
    assert_eq!(editor.rich().paragraphs.len(), 2);
    assert_eq!(editor.focus, at(&editor, 1, 0));
    let id = editor.rich().page_breaks[0].id.clone();
    assert!(editor.remove_page_break(&id));
    assert!(editor.rich().page_breaks.is_empty());
}

#[test]
fn page_breaks_refuse_a_text_selection() {
    let mut editor = word("Page one");
    select(&mut editor, (0, 0), (0, 4));
    assert!(!editor.insert_page_break());
    assert!(!is_available(&editor, "insert-page-break"));
}

#[test]
fn page_size_and_orientation_follow_the_layout_commands() {
    let mut editor = word("x");
    run_command(&mut editor, "layout-a4");
    run_command(&mut editor, "layout-landscape");
    let layout = reopen(&editor).page_layout;
    assert_eq!(layout.orientation, Orientation::Landscape);
    assert!(layout.width_points > layout.height_points);
    assert_eq!(paper_of(layout.width_points, layout.height_points), Some(markie_office::model::Paper::A4));
}

#[test]
fn tables_insert_after_the_caret_and_are_editable() {
    let mut editor = word("Before");
    caret(&mut editor, 0, 6);
    assert!(editor.insert_table(2, 3));
    let doc = editor.rich().clone();
    assert_eq!(doc.tables.len(), 1);
    assert_eq!(doc.tables[0].rows.len(), 2);
    assert_eq!(doc.tables[0].rows[0].cells.len(), 3);
    // The caret lands in the first cell; typing there edits that cell.
    let cell = doc.tables[0].rows[0].cells[0].paragraph_ids[0].clone();
    assert_eq!(editor.focus.paragraph_id, cell);
    assert!(editor.caret_table().is_some());
    assert!(editor.replace_selection("A1"));
    assert_eq!(editor.paragraph(&cell).unwrap().text, "A1");
    assert!(!is_available(&editor, "insert-picture"));
    let table = editor.rich().tables[0].id.clone();
    assert!(editor.delete_table(&table));
    assert!(editor.rich().tables.is_empty());
}

#[test]
fn links_need_a_selection_and_can_be_retargeted() {
    let mut editor = word("Visit Markie today");
    caret(&mut editor, 0, 3);
    assert!(!editor.set_link("https://example.com"));
    assert!(editor.error.is_some());
    select(&mut editor, (0, 6), (0, 12));
    assert!(editor.set_link("https://example.com/"));
    assert_eq!(editor.rich().hyperlinks.len(), 1);
    caret(&mut editor, 0, 8);
    assert!(editor.caret_link().is_some());
    assert!(editor.set_link("https://markiedocs.com/"));
    assert_eq!(reopen(&editor).hyperlinks[0].target, "https://markiedocs.com/");
    let id = editor.rich().hyperlinks[0].id.clone();
    assert!(editor.remove_link(&id));
    assert!(editor.rich().hyperlinks.is_empty());
}

#[test]
fn typing_inside_a_link_falls_back_to_the_range_edit_or_explains() {
    let mut editor = word("Visit Markie today");
    select(&mut editor, (0, 6), (0, 12));
    editor.set_link("https://example.com/");
    caret(&mut editor, 0, 8);
    let applied = editor.replace_selection("x");
    // Either the engine edits the link text safely, or nothing changes and a reason shows.
    if applied {
        assert_eq!(editor.rich().paragraphs[0].text, "Visit Maxrkie today");
    } else {
        assert!(editor.error.is_some());
        assert_eq!(editor.rich().paragraphs[0].text, "Visit Markie today");
    }
}

#[test]
fn comments_attach_to_the_caret_paragraph() {
    let mut editor = word("One\nTwo");
    caret(&mut editor, 1, 0);
    assert!(editor.add_comment("Check this", "Kirby"));
    let doc = reopen(&editor);
    assert_eq!(doc.comments.len(), 1);
    assert_eq!(doc.comments[0].author, "Kirby");
    assert_eq!(doc.comments[0].paragraph_id, doc.paragraphs[1].id);
    let id = editor.rich().comments[0].id.clone();
    assert!(editor.delete_comment(&id));
    assert!(editor.rich().comments.is_empty());
    assert!(!editor.add_comment("  ", "Kirby"));
}

#[test]
fn tracked_typing_makes_a_revision_that_can_be_accepted() {
    let mut editor = word("Plain text");
    editor.set_tracking(true);
    editor.review_author = "Kirby".into();
    caret(&mut editor, 0, 10);
    assert!(editor.replace_selection(" added"));
    let doc = editor.rich().clone();
    assert!(!doc.revisions.is_empty());
    assert_eq!(doc.paragraphs[0].text, "Plain text added");
    assert!(doc.original_text.is_some());
    // Untracked editing of a paragraph with revisions is refused.
    editor.set_tracking(false);
    assert!(!editor.replace_selection("!"));
    // The original view is read-only and shows the text without insertions.
    editor.set_original_view(true);
    assert!(!editor.can_mutate());
    assert!(available_commands(&editor).contains(&"review-final"));
    editor.set_original_view(false);
    assert!(editor.accept_all());
    assert!(editor.rich().revisions.is_empty());
    assert_eq!(texts(&reopen(&editor)), ["Plain text added"]);
}

#[test]
fn tracking_refuses_structural_edits() {
    let mut editor = word("A\nB");
    editor.set_tracking(true);
    caret(&mut editor, 0, 1);
    assert!(!editor.split());
    assert!(editor.error.as_deref().unwrap().contains("tracking"));
}

#[test]
fn pictures_scale_into_the_content_box() {
    let mut editor = word("Caption");
    caret(&mut editor, 0, 0);
    assert!(editor.insert_picture(png(2000, 100), "wide.png"));
    let picture = &editor.rich().images[0];
    let (max_w, _) = editor.content_box_points();
    assert!((picture.width_points - max_w).abs() < 0.01);
    assert_eq!(picture.alt_text, "wide.png");
    assert_eq!(reopen(&editor).images.len(), 1);
    let id = editor.rich().images[0].id.clone();
    assert!(editor.delete_picture(&id));
    assert!(editor.rich().images.is_empty());
}

#[test]
fn pictures_refuse_other_formats() {
    let error = picture_operation(b"GIF89a....".to_vec(), "x.gif", (400.0, 600.0), None).err().unwrap();
    assert!(error.contains("PNG and JPEG"));
}

#[test]
fn a_read_only_host_blocks_every_edit_but_copy() {
    let mut editor = word("Locked text");
    editor.host_read_only = true;
    caret(&mut editor, 0, 0);
    assert!(!editor.replace_selection("x"));
    assert!(!editor.toggle_bold());
    select(&mut editor, (0, 0), (0, 6));
    assert_eq!(editor.copy_text().as_deref(), Some("Locked"));
    assert!(editor.cut().is_none());
    assert_eq!(texts(editor.rich()), ["Locked text"]);
    assert!(!available_commands(&editor).contains(&"format-bold"));
}

#[test]
fn cut_copies_and_removes() {
    let mut editor = word("cut me out");
    select(&mut editor, (0, 4), (0, 7));
    assert_eq!(editor.cut().as_deref(), Some("me "));
    assert_eq!(texts(editor.rich()), ["cut out"]);
}

#[test]
fn select_all_spans_the_document() {
    let mut editor = word("a\nb\nc");
    editor.select_all();
    assert_eq!(editor.copy_text().as_deref(), Some("a\nb\nc"));
}

#[test]
fn arrows_cross_paragraphs_and_collapse_selections() {
    let mut editor = word("ab\ncd");
    caret(&mut editor, 0, 2);
    editor.move_horizontal(true, false);
    assert_eq!(editor.focus, at(&editor, 1, 0));
    editor.move_horizontal(false, true);
    assert_eq!(editor.anchor, at(&editor, 1, 0));
    assert_eq!(editor.focus, at(&editor, 0, 2));
    editor.move_horizontal(true, false);
    assert!(editor.is_collapsed());
    assert_eq!(editor.focus, at(&editor, 1, 0));
    editor.move_to_document_edge(true, false);
    assert_eq!(editor.focus, at(&editor, 1, 2));
    editor.move_word(false, false);
    assert_eq!(editor.focus, at(&editor, 1, 0));
}

#[test]
fn menu_commands_follow_the_selection_and_format() {
    let mut editor = word("text");
    let available = available_commands(&editor);
    for id in ["format-bold", "format-heading-1", "format-bullets", "insert-table", "insert-picture", "insert-page-break", "layout-a4", "review-comments"] {
        assert!(available.contains(&id), "{id}");
    }
    assert!(!available.contains(&"insert-link"));
    assert!(!available.contains(&"format-strike"));
    assert_eq!(run_command(&mut editor, "format-font"), Outcome::Open(Tool::Font));
    let rtf = WordEditor::new(create_rich_document(Format::Rtf, "text").unwrap());
    let available = available_commands(&rtf);
    assert!(available.contains(&"format-bold") && available.contains(&"format-align-center"));
    assert!(!available.contains(&"insert-table") && !available.contains(&"format-heading-1") && !available.contains(&"review-comments"));
    assert!(!available.contains(&"view-outline"));
    assert!(menu_commands(&editor, Some(Tool::Find)).is_empty());
    assert_eq!(menu_commands(&editor, None), available_commands(&editor));
}

#[test]
fn word_find_replaces_literal_matches_across_runs_in_one_undo_step() {
    use markie_office::model::RunFormat;

    let mut editor = word("Hi native. hi Native.\nHi native.");
    select(&mut editor, (0, 4), (0, 6));
    assert!(editor.format_selection(RunFormat { bold: Some(Some(true)), ..Default::default() }));
    let ranges = editor.find_text("native");
    assert_eq!(ranges.len(), 2);
    assert_eq!((ranges[0].anchor.offset, ranges[0].focus.offset), (3, 9));
    assert_eq!(editor.replace_found_text("native", "bad\ttext", None).unwrap_err(), "Find and replace cannot insert tabs or paragraph breaks.");
    assert_eq!(editor.replace_found_text("native", "local", None).unwrap(), 2);
    assert_eq!(texts(&reopen(&editor)), ["Hi local. hi Native.", "Hi local."]);
    editor.undo();
    assert_eq!(texts(editor.rich()), ["Hi native. hi Native.", "Hi native."]);
    assert_eq!(editor.replace_found_text("native", "again", Some(1)).unwrap(), 1);
    assert_eq!(texts(&reopen(&editor)), ["Hi native. hi Native.", "Hi again."]);
}

#[test]
fn paragraph_input_refuses_protected_runs_and_splits_across_runs() {
    let mut editor = word("make this bold");
    select(&mut editor, (0, 5), (0, 9));
    editor.toggle_bold();
    let paragraph = editor.rich().paragraphs[0].clone();
    assert!(paragraph.runs.len() >= 2);
    // A replacement across the run boundary edits both runs.
    let (edits, caret) = paragraph_input(&paragraph, 3, 7, "X").unwrap();
    assert_eq!(edits.len(), 2);
    assert_eq!(caret, 4);
    let mut locked = paragraph.clone();
    locked.runs[0].can_edit = false;
    assert!(paragraph_input(&locked, 0, 1, "x").is_err());
    assert!(paragraph_input(&paragraph, 0, 0, "tab\there").is_err());
}

#[test]
fn multibyte_offsets_stay_on_character_boundaries() {
    let mut editor = word("日本語");
    caret(&mut editor, 0, 4); // inside 本: snaps back to 3
    assert_eq!(editor.focus.offset, 3);
    editor.replace_selection("と");
    assert_eq!(texts(editor.rich()), ["日と本語"]);
    assert_eq!(editor.focus.offset, 6);
}

#[test]
fn a_restored_revision_opens_unsaved_until_saved() {
    let mut editor = WordEditor::new_unsaved(create_rich_document(Format::Docx, "restored").unwrap());
    assert!(editor.is_dirty(), "Save must write a restored revision");
    editor.mark_saved();
    assert!(!editor.is_dirty());
}

#[test]
fn incremental_typing_undo_redo_and_mixed_structural_history_round_trip() {
    let original = export_rich_document(&create_rich_document(Format::Docx, "First line\nSecond line\nThird line").unwrap()).unwrap();
    let mut editor = WordEditor::new(open_rich_document(Format::Docx, &original).unwrap());
    let assert_stats = |ed: &WordEditor| {
        assert_eq!(ed.word_count(), ed.rich().text.split_whitespace().count());
        assert_eq!(ed.text_utf16_len(), ed.rich().text.encode_utf16().count());
    };
    assert_stats(&editor);

    // Type several characters (including surrogate-pair emoji and whitespace) across paragraphs.
    caret(&mut editor, 0, 5);
    for ch in [" ", "new", " 🚀"] {
        assert!(editor.replace_selection(ch));
        assert_stats(&editor);
    }
    // Structural edit (bold on a range) interleaved with incremental typing.
    select(&mut editor, (1, 0), (1, 6));
    assert!(editor.toggle_bold());
    assert_stats(&editor);

    // More incremental typing after structural edit.
    caret(&mut editor, 2, 5);
    assert!(editor.replace_selection(" edited"));
    assert_stats(&editor);

    // Structural split (Enter) then more typing; Enter uses the incremental
    // structural fast path without bumping `structure_generation`.
    caret(&mut editor, 0, 5);
    let sg_before_split = editor.structure_generation();
    assert!(editor.split());
    assert_eq!(editor.structure_generation(), sg_before_split);
    assert!(editor.replace_selection("inserted "));
    assert_eq!(editor.structure_generation(), sg_before_split);
    assert_stats(&editor);

    let final_texts = texts(editor.rich());
    let final_saved = editor.export().unwrap();
    assert_eq!(texts(&open_rich_document(Format::Docx, &final_saved).unwrap()), final_texts);

    // Undo every step back to the original document:
    // " ", "new 🚀" (word + trailing space/emoji), bold, " edited", Enter, "inserted " = 6 steps.
    let mut steps = 0;
    while editor.can_undo() {
        editor.undo();
        assert_stats(&editor);
        steps += 1;
    }
    assert_eq!(steps, 6);
    assert!(!editor.is_dirty());
    assert_eq!(editor.export().unwrap(), original, "undoing mixed delta + snapshot history restores exact original bytes");

    // Redo every step forward and confirm exact match.
    for _ in 0..steps {
        assert!(editor.can_redo());
        editor.redo();
        assert_stats(&editor);
    }
    assert!(!editor.can_redo());
    assert_eq!(texts(editor.rich()), final_texts);
    assert_eq!(texts(&reopen(&editor)), final_texts);
}

#[test]
fn undo_limit_with_incremental_deltas_stays_consistent() {
    let mut editor = word("start ");
    caret(&mut editor, 0, 6);
    for i in 0..550usize {
        let word = format!("w{i} ");
        for ch in word.chars() {
            assert!(editor.replace_selection(&ch.to_string()));
        }
    }
    let full = editor.rich().paragraphs[0].text.clone();
    assert_eq!(editor.undo_len(), 500);

    let mut undone = 0;
    while editor.can_undo() {
        editor.undo();
        undone += 1;
    }
    assert_eq!(undone, 500);
    let expected_prefix: String = std::iter::once("start ".to_string())
        .chain((0..50usize).map(|i| format!("w{i} ")))
        .collect();
    assert_eq!(editor.rich().paragraphs[0].text, expected_prefix);

    for _ in 0..500 {
        editor.redo();
    }
    assert_eq!(editor.rich().paragraphs[0].text, full);
    assert_eq!(texts(&reopen(&editor)), [full]);
}

#[test]
fn word_autosave_recovery_round_trips_incremental_edits_and_undo() {
    use markie_core::office_recovery::RecoveryStore;

    let tmp = std::env::temp_dir().join(format!("markie-word-recovery-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let doc_path = tmp.join("draft.docx");
    let store = RecoveryStore::new(&tmp);

    let initial_bytes = export_rich_document(&create_rich_document(Format::Docx, "Para one\nPara two\nPara three").unwrap()).unwrap();
    let mut editor = WordEditor::new(open_rich_document(Format::Docx, &initial_bytes).unwrap());

    // Initial baseline revision (as on open).
    let r0 = store.put(&doc_path, "docx", &editor.export().unwrap()).unwrap();
    store.mark_exported(&doc_path, r0.revision).unwrap();

    // Incremental typing in paragraph 1 -> autosave recovery revision.
    caret(&mut editor, 1, 8);
    assert!(editor.replace_selection(" updated"));
    let rev1_bytes = editor.export().unwrap();
    let r1 = store.put(&doc_path, "docx", &rev1_bytes).unwrap();
    assert_ne!(r1.revision, r0.revision);

    // More typing in paragraph 2 -> autosave recovery revision.
    caret(&mut editor, 2, 10);
    assert!(editor.replace_selection(" finished"));
    let rev2_bytes = editor.export().unwrap();
    let r2 = store.put(&doc_path, "docx", &rev2_bytes).unwrap();

    // Undo paragraph 2 edit -> autosave recovery revision.
    editor.undo();
    let rev3_bytes = editor.export().unwrap();
    let r3 = store.put(&doc_path, "docx", &rev3_bytes).unwrap();
    assert_eq!(r3.sha256, r1.sha256);

    // Verify restoring revision 2 from recovery opens with exact text.
    let (restored_bytes, _) = store.restore(&doc_path, r2.revision).unwrap();
    let restored_doc = open_rich_document(Format::Docx, &restored_bytes).unwrap();
    assert_eq!(texts(&restored_doc), ["Para one", "Para two updated", "Para three finished"]);

    // Redo, save, and mark exported.
    editor.redo();
    let saved_bytes = editor.export().unwrap();
    editor.mark_saved();
    assert!(!editor.is_dirty());
    let r_saved = store.put(&doc_path, "docx", &saved_bytes).unwrap();
    store.mark_exported(&doc_path, r_saved.revision).unwrap();
    assert_eq!(store.index(&doc_path).unwrap().exported_revision, Some(r_saved.revision));
    assert_eq!(texts(&open_rich_document(Format::Docx, &saved_bytes).unwrap()), ["Para one", "Para two updated", "Para three finished"]);

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Some tools other than Word write a real tab inside `<w:t>`. Deleting it
/// and then undoing must bring it back, not drop the undo step.
#[test]
fn undo_restores_a_run_that_held_a_literal_tab() {
    let bytes = docx_body("<w:p><w:r><w:t xml:space=\"preserve\">left\tright</w:t></w:r></w:p>");
    let mut editor = WordEditor::new(open_rich_document(Format::Docx, &bytes).unwrap());
    assert_eq!(texts(editor.rich()), ["left\tright"]);
    caret(&mut editor, 0, 5);
    assert!(editor.backspace());
    assert_eq!(texts(editor.rich()), ["leftright"]);
    editor.undo();
    assert_eq!(texts(editor.rich()), ["left\tright"]);
    assert!(editor.error.is_none());
    editor.redo();
    assert_eq!(texts(editor.rich()), ["leftright"]);
    assert_eq!(texts(&reopen(&editor)), ["leftright"]);
}

/// After a structural edit gives the runs new XML, typing and then undoing
/// must leave those bytes as they were, not rewrite the run's tag.
#[test]
fn undo_after_a_merge_keeps_the_runs_bytes() {
    let bytes = docx_body("<w:p><w:r><w:t>Hello</w:t></w:r></w:p><w:p><w:r><w:t>world</w:t></w:r></w:p>");
    let mut editor = WordEditor::new(open_rich_document(Format::Docx, &bytes).unwrap());
    caret(&mut editor, 1, 0);
    assert!(editor.backspace());
    assert_eq!(texts(editor.rich()), ["Helloworld"]);
    let merged = editor.export().unwrap();
    for offset in [2, 10] {
        caret(&mut editor, 0, offset);
        editor.replace_selection("!");
        editor.undo();
        assert_eq!(texts(editor.rich()), ["Helloworld"]);
        assert_eq!(editor.export().unwrap(), merged, "typing at {offset} then undoing");
    }
}

/// The smallest DOCX package around `body`, for XML that `create_rich_document`
/// would never write.
fn docx_body(body: &str) -> Vec<u8> {
    use markie_office::zip::{ZipEntry, write_zip};
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr/></w:body></w:document>"#
    );
    let types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    write_zip(&[ZipEntry::new("[Content_Types].xml", types), ZipEntry::new("_rels/.rels", rels), ZipEntry::new("word/document.xml", document)], Default::default()).unwrap()
}

fn type_chars(editor: &mut WordEditor, text: &str) {
    let mut offset = 0;
    while offset < text.len() {
        let next = crate::text::next_boundary(text, offset);
        assert!(editor.replace_selection(&text[offset..next]));
        offset = next;
    }
}

/// Rule 1: typing at the caret joins one step until a word ends; a new step
/// starts when a letter or digit is typed right after a space or punctuation.
#[test]
fn undo_rule_1_word_boundary_typing() {
    let mut editor = word("");
    caret(&mut editor, 0, 0);
    type_chars(&mut editor, "hello world, 42!  next");
    assert_eq!(texts(editor.rich()), ["hello world, 42!  next"]);
    assert_eq!(editor.undo_len(), 4);

    editor.undo();
    assert_eq!(texts(editor.rich()), ["hello world, 42!  "]);
    assert_eq!(editor.focus.offset, "hello world, 42!  ".len());

    editor.undo();
    assert_eq!(texts(editor.rich()), ["hello world, "]);
    assert_eq!(editor.focus.offset, "hello world, ".len());

    editor.undo();
    assert_eq!(texts(editor.rich()), ["hello "]);
    assert_eq!(editor.focus.offset, "hello ".len());

    editor.undo();
    assert_eq!(texts(editor.rich()), [""]);
    assert_eq!(editor.focus.offset, 0);
    assert!(!editor.can_undo());

    // Redo mirrors caret and text step by step.
    for expected in ["hello ", "hello world, ", "hello world, 42!  ", "hello world, 42!  next"] {
        editor.redo();
        assert_eq!(texts(editor.rich()), [expected]);
        assert_eq!(editor.focus.offset, expected.len());
    }

    // Combining accents stay part of a word; digits after punctuation start a new step.
    let mut accented = word("");
    caret(&mut accented, 0, 0);
    type_chars(&mut accented, "cafe\u{301}.9");
    assert_eq!(accented.undo_len(), 2);
    accented.undo();
    assert_eq!(texts(accented.rich()), ["cafe\u{301}."]);
    accented.undo();
    assert_eq!(texts(accented.rich()), [""]);
}

/// Rule 2: a run of Backspace or Delete is one step, split by words the same way.
#[test]
fn undo_rule_2_backspace_and_delete_word_runs() {
    // Backspace across multiple words and punctuation.
    let mut editor = word("alpha beta, gamma");
    caret(&mut editor, 0, "alpha beta, gamma".len());
    for _ in 0.."alpha beta, gamma".len() {
        assert!(editor.backspace());
    }
    assert_eq!(texts(editor.rich()), [""]);
    // Step 1: ", gamma" (gamma + space + comma), Step 2: " beta" (beta + space), Step 3: "alpha".
    assert_eq!(editor.undo_len(), 3);

    editor.undo();
    assert_eq!(texts(editor.rich()), ["alpha"]);
    assert_eq!(editor.focus.offset, "alpha".len());

    editor.undo();
    assert_eq!(texts(editor.rich()), ["alpha beta"]);
    assert_eq!(editor.focus.offset, "alpha beta".len());

    editor.undo();
    assert_eq!(texts(editor.rich()), ["alpha beta, gamma"]);
    assert_eq!(editor.focus.offset, "alpha beta, gamma".len());

    // Forward Delete across multiple words and punctuation.
    let mut fwd = word("alpha, beta gamma");
    caret(&mut fwd, 0, 0);
    for _ in 0.."alpha, beta gamma".len() {
        assert!(fwd.delete_forward());
    }
    assert_eq!(texts(fwd.rich()), [""]);
    // Step 1: "alpha, ", Step 2: "beta ", Step 3: "gamma".
    assert_eq!(fwd.undo_len(), 3);

    fwd.undo();
    assert_eq!(texts(fwd.rich()), ["gamma"]);
    assert_eq!(fwd.focus.offset, 0);

    fwd.undo();
    assert_eq!(texts(fwd.rich()), ["beta gamma"]);
    assert_eq!(fwd.focus.offset, 0);

    fwd.undo();
    assert_eq!(texts(fwd.rich()), ["alpha, beta gamma"]);
    assert_eq!(fwd.focus.offset, 0);

    // Switching from Backspace to Forward Delete starts a new step.
    let mut mixed_dir = word("abcd");
    caret(&mut mixed_dir, 0, 2);
    assert!(mixed_dir.backspace());
    assert!(mixed_dir.delete_forward());
    assert_eq!(texts(mixed_dir.rich()), ["ad"]);
    assert_eq!(mixed_dir.undo_len(), 2);
    mixed_dir.undo();
    assert_eq!(texts(mixed_dir.rich()), ["acd"]);
    mixed_dir.undo();
    assert_eq!(texts(mixed_dir.rich()), ["abcd"]);
}

/// Rule 3: switching between typing and deleting starts a new step.
#[test]
fn undo_rule_3_switching_between_typing_and_deleting_starts_new_step() {
    let mut editor = word("base");
    caret(&mut editor, 0, 4);
    type_chars(&mut editor, "xy");
    assert!(editor.backspace());
    type_chars(&mut editor, "z");
    assert_eq!(texts(editor.rich()), ["basexz"]);
    assert_eq!(editor.undo_len(), 3);

    editor.undo();
    assert_eq!(texts(editor.rich()), ["basex"]);
    editor.undo();
    assert_eq!(texts(editor.rich()), ["basexy"]);
    editor.undo();
    assert_eq!(texts(editor.rich()), ["base"]);
}

/// Rule 4: moving the caret or changing the selection closes the step.
#[test]
fn undo_rule_4_caret_or_selection_move_closes_step() {
    let mut editor = word("start");
    caret(&mut editor, 0, 5);
    type_chars(&mut editor, "ab");
    // Move left then right back to the exact same caret offset via arrow keys.
    editor.move_horizontal(false, false);
    editor.move_horizontal(true, false);
    type_chars(&mut editor, "cd");
    // Click (set_caret) at the exact same offset also closes the step.
    caret(&mut editor, 0, 9);
    type_chars(&mut editor, "ef");
    assert_eq!(texts(editor.rich()), ["startabcdef"]);
    assert_eq!(editor.undo_len(), 3);

    editor.undo();
    assert_eq!(texts(editor.rich()), ["startabcd"]);
    editor.undo();
    assert_eq!(texts(editor.rich()), ["startab"]);
    editor.undo();
    assert_eq!(texts(editor.rich()), ["start"]);
}

/// Rule 5: Enter, paste, cut, formatting, find and replace, tables, pictures
/// and page setup are each a step of their own.
#[test]
fn undo_rule_5_structural_and_command_edits_are_standalone_steps() {
    use markie_office::model::{PageLayoutChange, Paper};

    let mut editor = word("alpha beta");
    caret(&mut editor, 0, 5);
    type_chars(&mut editor, "1");
    // Enter is its own step (does not merge with typing before or after).
    assert!(editor.split());
    type_chars(&mut editor, "2");
    assert_eq!(editor.undo_len(), 3);
    // Paste is its own step, even for one word without spaces.
    assert!(editor.paste("pasted"));
    type_chars(&mut editor, "3");
    assert_eq!(editor.undo_len(), 5);
    // Cut is its own step.
    select(&mut editor, (1, 0), (1, 1));
    assert_eq!(editor.cut().as_deref(), Some("2"));
    assert_eq!(editor.undo_len(), 6);
    // Formatting (bold) is its own step.
    select(&mut editor, (0, 0), (0, 5));
    assert!(editor.toggle_bold());
    assert_eq!(editor.undo_len(), 7);
    // Find and replace is its own step.
    assert_eq!(editor.replace_found_text("pasted", "found", None).unwrap(), 1);
    assert_eq!(editor.undo_len(), 8);
    // Table insert + delete are each a step of their own, restoring caret cleanly.
    caret(&mut editor, 1, 0);
    let before_table_caret = editor.focus.clone();
    assert!(editor.insert_table(1, 2));
    assert_eq!(editor.undo_len(), 9);
    let table_caret = editor.focus.clone();
    let table_id = editor.rich().tables[0].id.clone();
    assert!(editor.delete_table(&table_id));
    assert_eq!(editor.undo_len(), 10);
    // Picture insert + delete are each a step of their own.
    caret(&mut editor, 0, 0);
    assert!(editor.insert_picture(png(32, 32), "dot.png"));
    assert_eq!(editor.undo_len(), 11);
    let image_id = editor.rich().images[0].id.clone();
    assert!(editor.delete_picture(&image_id));
    assert_eq!(editor.undo_len(), 12);
    // Page setup is its own step.
    assert!(editor.set_page_layout(PageLayoutChange { paper: Some(Paper::A4), ..Default::default() }));
    assert_eq!(editor.undo_len(), 13);

    // Undo back past delete_table and insert_table to verify table caret restoration.
    for _ in 0..4 {
        editor.undo();
    }
    assert_eq!(editor.rich().tables.len(), 1);
    assert_eq!(editor.focus, table_caret);
    editor.undo();
    assert!(editor.rich().tables.is_empty());
    assert_eq!(editor.focus, before_table_caret);
    editor.redo();
    assert_eq!(editor.rich().tables.len(), 1);
    assert_eq!(editor.focus, table_caret);
}

/// Rule 6: an IME composition is committed as one standalone undo step.
#[test]
fn undo_rule_6_ime_composition_is_one_step() {
    let mut editor = word("pre");
    caret(&mut editor, 0, 3);
    type_chars(&mut editor, "A");
    let pos = editor.focus.clone();
    assert!(editor.commit_composition(pos.clone(), pos, "日本語 テスト"));
    type_chars(&mut editor, "B");
    assert_eq!(texts(editor.rich()), ["preA日本語 テストB"]);
    assert_eq!(editor.undo_len(), 3);

    editor.undo();
    assert_eq!(texts(editor.rich()), ["preA日本語 テスト"]);
    editor.undo();
    assert_eq!(texts(editor.rich()), ["preA"]);
    editor.undo();
    assert_eq!(texts(editor.rich()), ["pre"]);

    editor.redo();
    editor.redo();
    assert_eq!(texts(editor.rich()), ["preA日本語 テスト"]);
    assert_eq!(editor.focus.offset, "preA日本語 テスト".len());
}

/// Rule 7: undo puts the caret and selection back where the step began, and redo mirrors it.
#[test]
fn undo_rule_7_undo_and_redo_restore_caret_and_selection() {
    // Typing a word over a forward selection restores that selection on undo.
    let mut editor = word("hello world");
    let sel_start = at(&editor, 0, 6);
    let sel_end = at(&editor, 0, 11);
    editor.select(sel_start.clone(), sel_end.clone());
    type_chars(&mut editor, "there ");
    assert_eq!(texts(editor.rich()), ["hello there "]);
    let after_typing = at(&editor, 0, 12);
    assert_eq!((editor.anchor.clone(), editor.focus.clone()), (after_typing.clone(), after_typing.clone()));
    assert_eq!(editor.undo_len(), 1);

    editor.undo();
    assert_eq!(texts(editor.rich()), ["hello world"]);
    assert_eq!((editor.anchor.clone(), editor.focus.clone()), (sel_start.clone(), sel_end.clone()));

    editor.redo();
    assert_eq!(texts(editor.rich()), ["hello there "]);
    assert_eq!((editor.anchor.clone(), editor.focus.clone()), (after_typing.clone(), after_typing));

    // Reversed selection deleted via Backspace preserves anchor/focus direction on undo.
    let mut rev = word("hello world");
    let rev_anchor = at(&rev, 0, 11);
    let rev_focus = at(&rev, 0, 6);
    rev.select(rev_anchor.clone(), rev_focus.clone());
    assert!(rev.backspace());
    let collapsed = at(&rev, 0, 6);
    assert_eq!((rev.anchor.clone(), rev.focus.clone()), (collapsed.clone(), collapsed.clone()));
    rev.undo();
    assert_eq!(texts(rev.rich()), ["hello world"]);
    assert_eq!((rev.anchor.clone(), rev.focus.clone()), (rev_anchor, rev_focus));
    rev.redo();
    assert_eq!(texts(rev.rich()), ["hello "]);
    assert_eq!((rev.anchor.clone(), rev.focus.clone()), (collapsed.clone(), collapsed));

    // Cross-paragraph selection delete restores the cross-paragraph selection on undo.
    let mut cross = word("Alpha\nBeta\nGamma");
    let c_anchor = at(&cross, 0, 2);
    let c_focus = at(&cross, 2, 3);
    cross.select(c_anchor.clone(), c_focus.clone());
    assert!(cross.backspace());
    let c_after = at(&cross, 0, 2);
    assert_eq!(texts(cross.rich()), ["Alma"]);
    cross.undo();
    assert_eq!(texts(cross.rich()), ["Alpha", "Beta", "Gamma"]);
    assert_eq!((cross.anchor.clone(), cross.focus.clone()), (c_anchor, c_focus));
    cross.redo();
    assert_eq!(texts(cross.rich()), ["Alma"]);
    assert_eq!((cross.anchor.clone(), cross.focus.clone()), (c_after.clone(), c_after));
}

/// Rule 8: no time-based split (typing resumes the same word even after >500 ms).
#[test]
fn undo_rule_8_no_time_based_split() {
    let mut editor = word("");
    caret(&mut editor, 0, 0);
    type_chars(&mut editor, "hel");
    std::thread::sleep(std::time::Duration::from_millis(550));
    type_chars(&mut editor, "lo ");
    assert_eq!(texts(editor.rich()), ["hello "]);
    assert_eq!(editor.undo_len(), 1);
    editor.undo();
    assert_eq!(texts(editor.rich()), [""]);
}

/// Rule 9: history holds at least 500 steps, memory stays bounded, and
/// incremental typing/structural deltas do not copy the whole document.
#[test]
fn undo_rule_9_bounded_memory_and_no_whole_doc_copies() {
    // 1. Compact deltas on a 120-paragraph document stay tiny compared to a full snapshot.
    let body = (0..120).map(|i| format!("Paragraph {i}: The quick brown fox jumps over the lazy dog.")).collect::<Vec<_>>().join("\n");
    let mut editor = word(&body);
    let sg0 = editor.structure_generation();
    caret(&mut editor, 60, 15);
    for i in 0..10 {
        type_chars(&mut editor, &format!("word{i} "));
        assert!(editor.split());
        assert!(editor.backspace());
    }
    assert_eq!(editor.structure_generation(), sg0, "typing, Enter, and Backspace-join all stay in place");
    assert_eq!(editor.undo_len(), 30);
    let delta_bytes = editor.history_bytes();

    // 2. Heavy Snapshot edits evict oldest steps once `history_memory_limit` is exceeded,
    // while always retaining at least the most recent step and staying consistent.
    let mut bounded = word(&body);
    select(&mut bounded, (0, 0), (0, 9));
    assert!(bounded.toggle_bold());
    let one_snapshot = bounded.history_bytes();
    assert!(one_snapshot > 10_000, "sanity check: snapshot accounts for doc bytes ({one_snapshot})");
    // 30 steps of typing + Enter + Backspace-join together hold less memory than ONE full-doc snapshot!
    assert!(
        delta_bytes < one_snapshot,
        "expected 30 delta steps ({delta_bytes} bytes) < 1 full-doc snapshot ({one_snapshot} bytes)"
    );
    let limit = one_snapshot * 3 + one_snapshot / 2;
    bounded.set_history_memory_limit(limit);
    for _ in 0..12 {
        assert!(bounded.toggle_bold());
        assert!(bounded.history_bytes() <= limit, "history_bytes {} exceeded limit {limit}", bounded.history_bytes());
    }
    assert!(bounded.undo_len() >= 1 && bounded.undo_len() <= 3, "undo_len={}", bounded.undo_len());
    let retained = bounded.undo_len();
    for _ in 0..retained {
        bounded.undo();
    }
    assert!(!bounded.can_undo());
    for _ in 0..retained {
        bounded.redo();
    }
    assert_eq!(bounded.redo_len(), 0);
}

/// Undo and redo across a single word-sized group that mixes in-place text
/// deltas with a structural paragraph join (RangeDelta), on a Word-saved file
/// with `w:proofErr` and `w:lastRenderedPageBreak` markers.
#[test]
fn undo_and_redo_mixed_in_place_deltas_and_structural_edits_in_one_group() {
    let body = concat!(
        r#"<w:p><w:proofErr w:type="spellStart"/><w:r><w:t>Al</w:t><w:lastRenderedPageBreak/><w:t>pha</w:t></w:r><w:proofErr w:type="spellEnd"/></w:p>"#,
        r#"<w:p><w:proofErr w:type="gramStart"/><w:r><w:t>Beta</w:t><w:lastRenderedPageBreak/></w:r><w:proofErr w:type="gramEnd"/></w:p>"#,
        r#"<w:p><w:proofErr w:type="spellStart"/><w:r><w:t>Gamma</w:t></w:r><w:proofErr w:type="spellEnd"/></w:p>"#,
    );
    let original = docx_body(body);
    let mut editor = WordEditor::new(open_rich_document(Format::Docx, &original).unwrap());
    let sg0 = editor.structure_generation();

    // Start at end of "Beta" (paragraph 1, offset 4).
    let start_pos = at(&editor, 1, 4);
    editor.set_caret(start_pos.clone(), false);

    // 4 Backspaces delete "Beta" via in-place TextDeltas (invalidating p1's markers).
    // 5th Backspace at (p1, 0) deletes "\n" via in-place RangeDelta (joining p1 into p0).
    // Because "\n" is a separator right after deleting the word "Beta", all 5 stay in ONE step.
    for _ in 0..5 {
        assert!(editor.backspace());
    }
    assert_eq!(editor.structure_generation(), sg0, "Word-saved text + structural join stayed on fast path");
    assert_eq!(texts(editor.rich()), ["Alpha", "Gamma"]);
    assert_eq!(editor.undo_len(), 1);
    let after_step1 = at(&editor, 0, 5);
    assert_eq!(editor.focus, after_step1);

    // 6th Backspace deletes 'a' of "Alpha" -> starts step 2 (word char after separator "\n").
    assert!(editor.backspace());
    assert_eq!(texts(editor.rich()), ["Alph", "Gamma"]);
    assert_eq!(editor.undo_len(), 2);
    let after_step2 = at(&editor, 0, 4);
    assert_eq!(editor.focus, after_step2);

    // Undo step 2 -> restores 'a', caret at (p0, 5).
    editor.undo();
    assert_eq!(texts(editor.rich()), ["Alpha", "Gamma"]);
    assert_eq!(editor.focus, after_step1);
    assert_eq!(editor.structure_generation(), sg0);

    // Undo step 1 -> replays RangeDelta + TextDelta in reverse, restoring "Beta",
    // landing caret back at (p1, 4), and restoring exact original .docx bytes!
    editor.undo();
    assert_eq!(texts(editor.rich()), ["Alpha", "Beta", "Gamma"]);
    assert_eq!(editor.focus, start_pos);
    assert_eq!(editor.anchor, start_pos);
    assert!(!editor.is_dirty());
    assert_eq!(editor.structure_generation(), sg0);
    assert_eq!(editor.export().unwrap(), original, "undoing mixed delta + structural group restores exact original Word-saved bytes");

    // Redo step 1 -> re-applies TextDelta + RangeDelta in one step, caret at (p0, 5).
    editor.redo();
    assert_eq!(texts(editor.rich()), ["Alpha", "Gamma"]);
    assert_eq!(editor.focus, after_step1);
    assert_eq!(editor.anchor, after_step1);

    // Redo step 2 -> deletes 'a', caret at (p0, 4), reopens cleanly.
    editor.redo();
    assert_eq!(texts(editor.rich()), ["Alph", "Gamma"]);
    assert_eq!(editor.focus, after_step2);
    assert_eq!(texts(&reopen(&editor)), ["Alph", "Gamma"]);

    // Also verify Forward Delete mixing TextDelta + RangeDelta in one step!
    let mut fwd = WordEditor::new(open_rich_document(Format::Docx, &original).unwrap());
    let fwd_start = at(&fwd, 0, 0);
    fwd.set_caret(fwd_start.clone(), false);
    // 5 Forward Deletes remove "Alpha", 6th joins p1 into p0 (all 1 step), 7th deletes 'B' (step 2).
    for _ in 0..7 {
        assert!(fwd.delete_forward());
    }
    assert_eq!(texts(fwd.rich()), ["eta", "Gamma"]);
    assert_eq!(fwd.undo_len(), 2);
    fwd.undo();
    assert_eq!(texts(fwd.rich()), ["Beta", "Gamma"]);
    assert_eq!(fwd.focus, fwd_start);
    fwd.undo();
    assert_eq!(texts(fwd.rich()), ["Alpha", "Beta", "Gamma"]);
    assert_eq!(fwd.focus, fwd_start);
    assert_eq!(fwd.export().unwrap(), original);
    fwd.redo();
    assert_eq!(texts(fwd.rich()), ["Beta", "Gamma"]);
    assert_eq!(fwd.focus, fwd_start);
}

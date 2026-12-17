//! Differential test suite verifying that incremental DOCX typing, derived-marker
//! invalidation/undo, structural range edits (Enter, Backspace, Delete, selection
//! deletes, multi-line paste), and compact delta undo/redo produce the EXACT same
//! document model and byte-identical exported `.docx` as full rebuilds (ENG-9548).

#[allow(unused_imports)]
#[path = "common/docx_fixture.rs"]
mod docx_fixture;

use docx_fixture::*;
use markie_office::docx::{DocxRangeDelta, InPlaceRangeOutcome, grapheme_boundary};
use unicode_segmentation::UnicodeSegmentation as _;

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn range(&mut self, n: usize) -> usize {
        if n <= 1 {
            0
        } else {
            (self.next_u64() as usize) % n
        }
    }
}

fn grapheme_offsets(text: &str) -> Vec<usize> {
    let mut offsets: Vec<usize> = text.grapheme_indices(true).map(|(i, _)| i).collect();
    offsets.push(text.len());
    offsets
}

/// Pure paragraph-level run edit builder (matching `WordEditor::paragraph_input`).
fn paragraph_run_edits(p: &Paragraph, start: usize, end: usize, insert: &str) -> Option<Vec<TextEdit>> {
    if start > end || end > p.text.len() || insert.contains(['\r', '\n', '\t']) || !p.revision_ids.is_empty() {
        return None;
    }
    if !grapheme_boundary(&p.text, start) || !grapheme_boundary(&p.text, end) {
        return None;
    }
    if &p.text[start..end] == insert {
        return Some(Vec::new());
    }
    let mut edits = Vec::new();
    let mut offset = 0;
    let mut inserted = false;
    for run in &p.runs {
        let from = offset;
        let to = offset + run.text.len();
        offset = to;
        let overlap = from < end && to > start;
        let insertion = !inserted && ((start >= from && start < to) || (start == p.text.len() && to == start));
        if !overlap && !insertion {
            continue;
        }
        if !run.can_edit || run.hyperlink_id.is_some() || !run.page_breaks.is_empty() {
            return None;
        }
        let head_end = start.saturating_sub(from).min(run.text.len());
        let tail_start = end.saturating_sub(from).min(run.text.len());
        let next = format!("{}{}{}", &run.text[..head_end], if inserted { "" } else { insert }, &run.text[tail_start..]);
        inserted = true;
        if next != run.text {
            edits.push(TextEdit { run_id: run.id.clone(), text: next });
        }
    }
    inserted.then_some(edits)
}

enum FastStep {
    Text { inverse: Vec<TextEdit>, newly_invalidated: Vec<usize>, revision: u64 },
    Range { inverse: DocxRangeDelta },
    Snapshot(Box<DocxDocument>),
}

fn assert_docs_identical(fast: &DocxDocument, oracle: &DocxDocument, ctx: &str) {
    assert_eq!(fast.doc.text, oracle.doc.text, "text mismatch ({ctx})");
    assert_eq!(fast.doc.original_text, oracle.doc.original_text, "original_text mismatch ({ctx})");
    assert_eq!(fast.doc.paragraphs, oracle.doc.paragraphs, "paragraphs mismatch ({ctx})");
    assert_eq!(fast.doc.blocks, oracle.doc.blocks, "blocks mismatch ({ctx})");
    assert_eq!(fast.doc.tables, oracle.doc.tables, "tables mismatch ({ctx})");
    assert_eq!(fast.doc.pages, oracle.doc.pages, "pages mismatch ({ctx})");
    assert_eq!(fast.doc.images, oracle.doc.images, "images mismatch ({ctx})");
    assert_eq!(fast.doc.floats, oracle.doc.floats, "floats mismatch ({ctx})");
    assert_eq!(fast.doc.notes, oracle.doc.notes, "notes mismatch ({ctx})");
    assert_eq!(fast.doc.hyperlinks, oracle.doc.hyperlinks, "hyperlinks mismatch ({ctx})");
    assert_eq!(fast.doc.page_breaks, oracle.doc.page_breaks, "page breaks mismatch ({ctx})");
    assert_eq!(fast.doc.locked, oracle.doc.locked, "locked kinds mismatch ({ctx})");
    assert_eq!(fast.doc.modified, oracle.doc.modified, "modified mismatch ({ctx})");
    assert_eq!(fast.doc.revision, oracle.doc.revision, "revision mismatch ({ctx})");

    let fast_bytes = export_docx(fast).unwrap_or_else(|e| panic!("fast export failed ({ctx}): {}", e.message));
    let oracle_bytes = export_docx(oracle).unwrap_or_else(|e| panic!("oracle export failed ({ctx}): {}", e.message));
    if fast_bytes != oracle_bytes {
        let fxml = document_xml(&fast_bytes);
        let oxml = document_xml(&oracle_bytes);
        assert_eq!(fxml, oxml, "word/document.xml mismatch ({ctx})");
        assert_eq!(fast_bytes, oracle_bytes, "zip bytes mismatch ({ctx})");
    }

    let reopened = open_docx(&fast_bytes, DEFAULT_ZIP_LIMITS).unwrap_or_else(|e| panic!("reopen failed ({ctx}): {}", e.message));
    assert_eq!(reopened.doc.text, fast.doc.text, "reopened text mismatch ({ctx})");
    assert!(reopened.doc.can_edit, "reopened read-only ({ctx}): {:?}", reopened.doc.diagnostics);
    assert_eq!(reopened.doc.locked, fast.doc.locked, "reopened locked kinds mismatch ({ctx})");
    assert_eq!(reopened.locked_source().unwrap(), fast.locked_source().unwrap(), "reopened locks mismatch ({ctx})");
    assert_eq!(reopened.doc.paragraphs.len(), fast.doc.paragraphs.len(), "reopened paragraph count mismatch ({ctx})");
    assert_eq!(reopened.doc.blocks.len(), fast.doc.blocks.len(), "reopened blocks count mismatch ({ctx})");
    assert_eq!(reopened.doc.tables.len(), fast.doc.tables.len(), "reopened tables count mismatch ({ctx})");
    for (i, (a, b)) in reopened.doc.paragraphs.iter().zip(&fast.doc.paragraphs).enumerate() {
        assert_eq!(a.text, b.text, "reopened para {i} text mismatch ({ctx})");
        assert_eq!(a.style_id, b.style_id, "reopened para {i} style_id mismatch ({ctx})");
        assert_eq!(a.display, b.display, "reopened para {i} display mismatch ({ctx})");
        assert_eq!(a.runs.len(), b.runs.len(), "reopened para {i} run count mismatch ({ctx})");
        for (r, (ra, rb)) in a.runs.iter().zip(&b.runs).enumerate() {
            assert_eq!(ra.text, rb.text, "reopened para {i} run {r} text mismatch ({ctx})");
            assert_eq!(ra.style, rb.style, "reopened para {i} run {r} style mismatch ({ctx})");
            assert_eq!(ra.resolved_style, rb.resolved_style, "reopened para {i} run {r} resolved_style mismatch ({ctx})");
        }
    }
}

fn assert_untouched_parts_identical(original_bytes: &[u8], exported_bytes: &[u8], ctx: &str) {
    let orig = read_zip(original_bytes, DEFAULT_ZIP_LIMITS).unwrap();
    let exp = read_zip(exported_bytes, DEFAULT_ZIP_LIMITS).unwrap();
    for entry in orig.iter().filter(|e| e.name != "word/document.xml") {
        let got = exp.iter().find(|e| e.name == entry.name).expect("missing zip part");
        assert_eq!(got.data, entry.data, "untouched ZIP part {} changed ({ctx})", entry.name);
    }
}

/// Every drawing, note mark, content control and table in the main part, read
/// from the XML with no help from the engine: start tag to matching end tag,
/// in document order. The random edits delete none of them, and those the
/// engine locks must come back byte for byte.
fn fixed_parts(document: &str) -> Vec<&str> {
    const NAMES: [&str; 8] = ["w:drawing", "w:pict", "w:object", "mc:AlternateContent", "w:sdt", "w:footnoteReference", "w:endnoteReference", "w:background"];
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = document[at..].find('<').map(|i| at + i) {
        let tag_end = open + document[open..].find('>').unwrap() + 1;
        at = tag_end;
        let name = document[open + 1..tag_end].split([' ', '/', '>', '\n']).next().unwrap();
        if !NAMES.contains(&name) {
            continue;
        }
        let mut end = tag_end;
        if !document[open..tag_end].ends_with("/>") {
            let (start, close) = (format!("<{name}"), format!("</{name}>"));
            let mut depth = 1;
            while depth > 0 {
                let next_close = end + document[end..].find(&close).unwrap();
                let next_open = document[end..next_close].match_indices(&start).find(|(i, _)| {
                    document[end + i + start.len()..].starts_with([' ', '>'])
                });
                match next_open {
                    Some((i, _)) => {
                        depth += 1;
                        end += i + start.len();
                    }
                    None => {
                        depth -= 1;
                        end = next_close + close.len();
                    }
                }
            }
        }
        out.push(&document[open..end]);
        at = end;
    }
    out
}

fn build_rich_fixtures() -> Vec<(&'static str, Vec<u8>, String)> {
    const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
    let theme_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office Theme"><a:themeElements><a:fontScheme name="Office"><a:majorFont><a:latin typeface="Cambria"/><a:ea typeface="MS Mincho"/><a:cs typeface="Times New Roman"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface="Yu Gothic"/><a:cs typeface="Arial"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#;
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="majorHAnsi" w:hAnsiTheme="minorHAnsi"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style></w:styles>"#
    );
    let sentinel = r#"<w:p><w:r><w:t>SENTINEL_UNTOUCHED_PARA_000</w:t></w:r></w:p>"#.to_string();

    let make_pkg = |body_xml: &str, extra_doc_attrs: &str| -> Vec<u8> {
        let mut entries = read_zip(&export(&create_docx("Seed").unwrap()), DEFAULT_ZIP_LIMITS).unwrap();
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W}" {extra_doc_attrs}><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
        );
        entries.iter_mut().find(|e| e.name == "word/document.xml").unwrap().data = doc_xml.into_bytes();
        entries.push(ZipEntry::new(
            "word/_rels/document.xml.rels",
            format!(r#"<Relationships xmlns="{REL}"><Relationship Id="rId2" Type="{R}/styles" Target="styles.xml"/><Relationship Id="rId3" Type="{R}/theme" Target="theme/theme1.xml"/></Relationships>"#),
        ));
        entries.push(ZipEntry::new("word/styles.xml", styles_xml.clone()));
        entries.push(ZipEntry::new("word/theme/theme1.xml", theme_xml));
        entries.push(ZipEntry::new("custom/preserved.bin", vec![0xDE, 0xAD, 0xBE, 0xEF, 42]));
        change_xml(&mut entries, "[Content_Types].xml", |x| {
            x.replace(
                "</Types>",
                r#"<Default Extension="bin" ContentType="application/octet-stream"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>"#,
            )
        });
        write_zip(&entries, DEFAULT_ZIP_LIMITS).unwrap()
    };

    // 1. Plain multi-paragraph
    let f1_body = format!(
        "{sentinel}<w:p><w:r><w:t xml:space=\"preserve\">Alpha beta gamma</w:t></w:r></w:p><w:p><w:r><w:t xml:space=\"preserve\">Delta epsilon zeta</w:t></w:r></w:p><w:p><w:r><w:t xml:space=\"preserve\">Eta theta iota</w:t></w:r></w:p><w:p><w:r><w:t xml:space=\"preserve\">Kappa lambda mu</w:t></w:r></w:p>"
    );

    // 2. Mixed runs, borders/shading neighbor joins, w14 paraId/textId, rsidR, contextualSpacing
    let border_ppr = r#"<w:pPr><w:pBdr><w:top w:val="single" w:sz="4" w:space="1" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="1" w:color="auto"/></w:pBdr><w:shd w:val="clear" w:color="auto" w:fill="EEEEEE"/><w:contextualSpacing/></w:pPr>"#;
    let f2_body = format!(
        r#"{sentinel}<w:p w:rsidR="00112233" w14:paraId="12345678" w14:textId="22345678">{border_ppr}<w:r><w:rPr><w:b/></w:rPr><w:t>Bold</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve"> Italic</w:t></w:r></w:p><w:p w14:paraId="33333333">{border_ppr}<w:r><w:t>Second boxed</w:t></w:r></w:p><w:p><w:r><w:t>Plain third</w:t></w:r></w:p>"#
    );

    // 3. Word-saved with proofErr, standalone lastRenderedPageBreak, and cache_split runs
    let f3_body = format!(
        r#"{sentinel}<w:p><w:proofErr w:type="spellStart"/><w:r><w:t>First</w:t><w:lastRenderedPageBreak/><w:t xml:space="preserve"> split run</w:t></w:r><w:proofErr w:type="spellEnd"/></w:p><w:p><w:proofErr w:type="gramStart"/><w:r><w:t>Second cached</w:t><w:lastRenderedPageBreak/></w:r><w:proofErr w:type="gramEnd"/></w:p><w:p><w:r><w:t>Third</w:t></w:r><w:proofErr w:type="spellStart"/><w:r><w:t xml:space="preserve"> word</w:t><w:lastRenderedPageBreak/><w:t>s</w:t></w:r><w:proofErr w:type="spellEnd"/></w:p><w:p><w:proofErr w:type="spellStart"/><w:r><w:t>Fourth</w:t></w:r><w:proofErr w:type="spellEnd"/></w:p>"#
    );

    // 4. Document with body paragraphs and editable table cells
    let f4_body = format!(
        r#"{sentinel}<w:p><w:r><w:t>Before table one</w:t></w:r></w:p><w:p><w:r><w:t>Before table two</w:t></w:r></w:p><w:tbl><w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell A1</w:t></w:r></w:p><w:p><w:r><w:t>Cell A1 line 2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cell B1</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:t>After table one</w:t></w:r></w:p><w:p><w:r><w:t>After table two</w:t></w:r></w:p>"#
    );

    // 5. Inter-paragraph whitespace, self-closing `<w:t/>`, authored empty run, Unicode graphemes
    let f5_body = format!(
        "{sentinel}\n  <w:p><w:r><w:rPr><w:b/></w:rPr><w:t/></w:r><w:r><w:t>A👨\u{200d}👩\u{200d}👧\u{200d}👦e\u{301}Z</w:t></w:r></w:p>\n  <w:p><w:r><w:t>日本語テスト</w:t></w:r></w:p>\n  <w:p><w:r><w:t xml:space=\"preserve\">café &amp; résumé</w:t></w:r></w:p>"
    );

    // 6. Multiple sections + Heading1
    let f6_body = format!(
        r#"{sentinel}<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Section One Title</w:t></w:r></w:p><w:p><w:r><w:t>Body one</w:t></w:r></w:p><w:p><w:r><w:t>Body two</w:t></w:r></w:p><w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>Section break para</w:t></w:r></w:p><w:p><w:r><w:t>Section two body A</w:t></w:r></w:p><w:p><w:r><w:t>Section two body B</w:t></w:r></w:p>"#
    );

    vec![
        ("plain", make_pkg(&f1_body, ""), sentinel.clone()),
        ("mixed-borders-w14", make_pkg(&f2_body, &format!(r#"xmlns:w14="{W14}""#)), sentinel.clone()),
        ("word-saved-derived", make_pkg(&f3_body, ""), sentinel.clone()),
        ("tables-and-body", make_pkg(&f4_body, ""), sentinel.clone()),
        ("ws-empty-unicode", make_pkg(&f5_body, ""), sentinel.clone()),
        ("sections-and-headings", make_pkg(&f6_body, ""), sentinel),
    ]
}

#[derive(Default)]
struct DiffStats {
    sequences: usize,
    fast_text: usize,
    fast_range: usize,
    fast_format: usize,
    undos: usize,
    redos: usize,
}

#[allow(clippy::too_many_arguments)]
fn run_random_sequence(
    fx_name: &str,
    original_bytes: &[u8],
    sentinel: Option<&str>,
    min_para_idx: usize,
    seed: u64,
    seq: usize,
    steps_per_sequence: usize,
    check_every: usize,
    stats: &mut DiffStats,
) {
    let inserts = ["a", " ", "x!", "é", "日", "<&>", "hello ", "pasted line", "one\ntwo", "\n", "\n\n", ""];
    stats.sequences += 1;
    let mut rng = Rng::new(seed);
    let mut fast = open(original_bytes);
    let mut oracle = open(original_bytes);
    assert!(fast.can_edit, "fixture {fx_name} must open editable: {:?}", fast.diagnostics);
    let original_xml = document_xml(original_bytes);
    let original_fixed = fixed_parts(&original_xml);
    let original_locked = fast.locked_source().unwrap();

    let mut fast_undo: Vec<FastStep> = Vec::new();
    let mut fast_redo: Vec<FastStep> = Vec::new();
    let mut oracle_undo: Vec<DocxDocument> = Vec::new();
    let mut oracle_redo: Vec<DocxDocument> = Vec::new();

    for step in 0..steps_per_sequence {
        let ctx = format!("{fx_name} seq={seq} step={step}");
        let n_paras = fast.doc.paragraphs.len();
        if n_paras <= min_para_idx {
            break;
        }
        let avail = n_paras - min_para_idx;
        let action = rng.range(100);

        if action < 18 && !fast_undo.is_empty() {
            // Undo
            let fstep = fast_undo.pop().unwrap();
            let prev_oracle = oracle_undo.pop().unwrap();
            let cur_oracle = std::mem::replace(&mut oracle, prev_oracle);
            oracle_redo.push(cur_oracle);
            match fstep {
                FastStep::Text { inverse, newly_invalidated, revision } => {
                    let patch = fast.restore_text_patch_in_place(&inverse, &newly_invalidated, revision).unwrap().unwrap();
                    fast_redo.push(FastStep::Text {
                        inverse: patch.inverse,
                        newly_invalidated: patch.newly_invalidated,
                        revision: patch.previous_revision,
                    });
                }
                FastStep::Range { inverse } => {
                    let patch = fast.restore_range_in_place(inverse).unwrap();
                    fast_redo.push(FastStep::Range { inverse: patch.inverse });
                }
                FastStep::Snapshot(prev_fast) => {
                    let cur_fast = std::mem::replace(&mut fast, *prev_fast);
                    fast_redo.push(FastStep::Snapshot(Box::new(cur_fast)));
                }
            }
            stats.undos += 1;
        } else if action < 56 && !fast_redo.is_empty() {
            // Redo
            let fstep = fast_redo.pop().unwrap();
            let next_oracle = oracle_redo.pop().unwrap();
            let cur_oracle = std::mem::replace(&mut oracle, next_oracle);
            oracle_undo.push(cur_oracle);
            match fstep {
                FastStep::Text { inverse, newly_invalidated, revision } => {
                    let patch = fast.restore_text_patch_in_place(&inverse, &newly_invalidated, revision).unwrap().unwrap();
                    fast_undo.push(FastStep::Text {
                        inverse: patch.inverse,
                        newly_invalidated: patch.newly_invalidated,
                        revision: patch.previous_revision,
                    });
                }
                FastStep::Range { inverse } => {
                    let patch = fast.restore_range_in_place(inverse).unwrap();
                    fast_undo.push(FastStep::Range { inverse: patch.inverse });
                }
                FastStep::Snapshot(next_fast) => {
                    let cur_fast = std::mem::replace(&mut fast, *next_fast);
                    fast_undo.push(FastStep::Snapshot(Box::new(cur_fast)));
                }
            }
            stats.redos += 1;
        } else if action < 56 {
            // Single-paragraph typing, plain backspace, in-paragraph selection delete, or one-line paste
            let p_idx = min_para_idx + rng.range(avail);
            let p = &fast.doc.paragraphs[p_idx];
            let offs = grapheme_offsets(&p.text);
            let a_i = rng.range(offs.len());
            let b_i = rng.range(offs.len());
            let (start, end) = if a_i <= b_i { (offs[a_i], offs[b_i]) } else { (offs[b_i], offs[a_i]) };
            let insert = inserts[rng.range(8)]; // non-newline
            if let Some(edits) = paragraph_run_edits(p, start, end, insert)
                && !edits.is_empty()
            {
                let fast_res = fast.replace_text_in_place(&edits);
                let oracle_res = replace_docx_text(&oracle, &edits);
                assert_eq!(fast_res.is_ok(), oracle_res.is_ok(), "text ok mismatch ({ctx})");
                if let (Ok(Some(patch)), Ok(next_oracle)) = (fast_res, oracle_res) {
                    fast_undo.push(FastStep::Text {
                        inverse: patch.inverse,
                        newly_invalidated: patch.newly_invalidated,
                        revision: patch.previous_revision,
                    });
                    fast_redo.clear();
                    let prev_o = std::mem::replace(&mut oracle, next_oracle);
                    oracle_undo.push(prev_o);
                    oracle_redo.clear();
                    stats.fast_text += 1;
                }
            }
        } else if action < 86 {
            // Structural range edit: Enter mid/start/end, Backspace at start, Delete at end,
            // cross-paragraph selection delete, or multi-line paste!
            let p0_idx = min_para_idx + rng.range(avail);
            let mode = rng.range(5);
            let (a_idx, a_off, b_idx, b_off, rep) = match mode {
                0 => {
                    // Enter at random offset (start, mid, or end)
                    let offs = grapheme_offsets(&fast.doc.paragraphs[p0_idx].text);
                    let off = offs[rng.range(offs.len())];
                    (p0_idx, off, p0_idx, off, "\n")
                }
                1 => {
                    // Backspace at paragraph start (join with previous, keeping sentinel untouched)
                    let target = p0_idx.max(min_para_idx + 1).min(n_paras - 1);
                    if target <= min_para_idx {
                        continue;
                    }
                    let prev_len = fast.doc.paragraphs[target - 1].text.len();
                    (target - 1, prev_len, target, 0, "")
                }
                2 => {
                    // Delete at paragraph end (join with next)
                    if p0_idx + 1 >= n_paras {
                        continue;
                    }
                    let cur_len = fast.doc.paragraphs[p0_idx].text.len();
                    (p0_idx, cur_len, p0_idx + 1, 0, "")
                }
                3 => {
                    // Cross-paragraph selection delete or replace (possibly reversed anchor/focus)
                    let span = 1 + rng.range(3.min(n_paras - 1 - p0_idx).max(1));
                    let p1_idx = (p0_idx + span).min(n_paras - 1);
                    let o0 = grapheme_offsets(&fast.doc.paragraphs[p0_idx].text);
                    let o1 = grapheme_offsets(&fast.doc.paragraphs[p1_idx].text);
                    let off0 = o0[rng.range(o0.len())];
                    let off1 = o1[rng.range(o1.len())];
                    let text = inserts[rng.range(inserts.len())];
                    if rng.range(2) == 0 {
                        (p0_idx, off0, p1_idx, off1, text)
                    } else {
                        (p1_idx, off1, p0_idx, off0, text)
                    }
                }
                _ => {
                    // Multi-line paste inside one paragraph
                    let offs = grapheme_offsets(&fast.doc.paragraphs[p0_idx].text);
                    let i0 = rng.range(offs.len());
                    let i1 = rng.range(offs.len());
                    let (s, e) = if i0 <= i1 { (offs[i0], offs[i1]) } else { (offs[i1], offs[i0]) };
                    let text = if rng.range(2) == 0 { "line1\nline2" } else { "\n\n" };
                    (p0_idx, s, p0_idx, e, text)
                }
            };
            let range = TextRange {
                anchor: TextPosition { paragraph_id: fast.doc.paragraphs[a_idx].id.clone(), offset: a_off },
                focus: TextPosition { paragraph_id: fast.doc.paragraphs[b_idx].id.clone(), offset: b_off },
            };
            let oracle_res = replace_docx_range(&oracle, &range, rep);
            let fast_res = fast.replace_range_in_place(&range, rep);
            match (fast_res, oracle_res) {
                (Ok(InPlaceRangeOutcome::NoOp(f_sel)), Ok(o_edit)) => {
                    assert_eq!(f_sel, o_edit.selection, "NoOp selection mismatch ({ctx})");
                    assert_eq!(o_edit.document.revision, oracle.revision, "expected oracle NoOp ({ctx})");
                }
                (Ok(InPlaceRangeOutcome::Applied(patch)), Ok(o_edit)) => {
                    assert_eq!(patch.selection, o_edit.selection, "Applied selection mismatch ({ctx})");
                    fast_undo.push(FastStep::Range { inverse: patch.inverse });
                    fast_redo.clear();
                    let prev_o = std::mem::replace(&mut oracle, o_edit.document);
                    oracle_undo.push(prev_o);
                    oracle_redo.clear();
                    stats.fast_range += 1;
                }
                (Ok(InPlaceRangeOutcome::Fallback), Ok(o_edit)) => {
                    let next_fast = replace_docx_range(&fast, &range, rep).unwrap();
                    assert_eq!(next_fast.selection, o_edit.selection, "Fallback selection mismatch ({ctx})");
                    let prev_f = std::mem::replace(&mut fast, next_fast.document);
                    fast_undo.push(FastStep::Snapshot(Box::new(prev_f)));
                    fast_redo.clear();
                    let prev_o = std::mem::replace(&mut oracle, o_edit.document);
                    oracle_undo.push(prev_o);
                    oracle_redo.clear();
                }
                (Ok(InPlaceRangeOutcome::Fallback), Err(_)) => {
                    assert!(replace_docx_range(&fast, &range, rep).is_err(), "Fallback should also err ({ctx})");
                }
                (Err(fe), Err(oe)) => {
                    assert_eq!(fe.code, oe.code, "error code mismatch ({ctx}): fast={fe:?}, oracle={oe:?}");
                }
                (f, o) => {
                    panic!("fast/oracle divergence ({ctx}): fast={f:?}, oracle_ok={}", o.is_ok());
                }
            }
        } else {
            // Single-paragraph formatting (`FormatRun`, `FormatRange`, `FormatParagraph`) via
            // `apply_format_in_place` verified against `apply_docx_operations`, plus occasional
            // full-rebuild `apply_docx_operations` to verify `State::materialize()` preserves IDs!
            let p_idx = min_para_idx + rng.range(avail);
            let p = &fast.doc.paragraphs[p_idx];
            let pid = p.id.clone();
            let fmt_mode = rng.range(4);
            let op = match fmt_mode {
                0 if !p.runs.is_empty() => {
                    let r_idx = rng.range(p.runs.len());
                    Operation::FormatRun {
                        run_id: p.runs[r_idx].id.clone(),
                        style: RunFormat {
                            bold: Some(Some(rng.range(2) == 0)),
                            italic: (rng.range(2) == 0).then_some(Some(rng.range(2) == 0)),
                            ..Default::default()
                        },
                    }
                }
                1 if !p.text.is_empty() => {
                    let offs = grapheme_offsets(&p.text);
                    let i0 = rng.range(offs.len().saturating_sub(1).max(1));
                    let i1 = i0 + 1 + rng.range(offs.len() - 1 - i0);
                    Operation::FormatRange {
                        paragraph_id: pid,
                        start: offs[i0],
                        end: offs[i1],
                        style: RunFormat {
                            bold: Some(Some(rng.range(2) == 0)),
                            color: (rng.range(2) == 0).then_some(Some("CC3300".into())),
                            ..Default::default()
                        },
                    }
                }
                2 => Operation::FormatParagraph {
                    paragraph_id: pid,
                    format: ParagraphFormat {
                        alignment: Some(Some(["left", "center", "right", "both"][rng.range(4)].into())),
                        ..Default::default()
                    },
                },
                _ => {
                    let op = Operation::FormatParagraph {
                        paragraph_id: pid,
                        format: ParagraphFormat {
                            spacing_after_points: Some(Some(if rng.range(2) == 0 { 6.0 } else { 12.0 })),
                            ..Default::default()
                        },
                    };
                    let f_res = apply_docx_operations(&fast, std::slice::from_ref(&op));
                    let o_res = apply_docx_operations(&oracle, &[op]);
                    assert_eq!(f_res.is_ok(), o_res.is_ok(), "op ok mismatch ({ctx})");
                    if let (Ok(nf), Ok(no)) = (f_res, o_res) {
                        let prev_f = std::mem::replace(&mut fast, nf);
                        fast_undo.push(FastStep::Snapshot(Box::new(prev_f)));
                        fast_redo.clear();
                        let prev_o = std::mem::replace(&mut oracle, no);
                        oracle_undo.push(prev_o);
                        oracle_redo.clear();
                    }
                    continue;
                }
            };
            let oracle_res = apply_docx_operations(&oracle, std::slice::from_ref(&op));
            let fast_res = fast.apply_format_in_place(&op);
            match (fast_res, oracle_res) {
                (Ok(InPlaceRangeOutcome::Applied(patch)), Ok(next_o)) => {
                    fast_undo.push(FastStep::Range { inverse: patch.inverse });
                    fast_redo.clear();
                    let prev_o = std::mem::replace(&mut oracle, next_o);
                    oracle_undo.push(prev_o);
                    oracle_redo.clear();
                    stats.fast_format += 1;
                }
                (Ok(InPlaceRangeOutcome::Fallback), Ok(next_o)) => {
                    let next_f = apply_docx_operations(&fast, std::slice::from_ref(&op)).unwrap();
                    let prev_f = std::mem::replace(&mut fast, next_f);
                    fast_undo.push(FastStep::Snapshot(Box::new(prev_f)));
                    fast_redo.clear();
                    let prev_o = std::mem::replace(&mut oracle, next_o);
                    oracle_undo.push(prev_o);
                    oracle_redo.clear();
                }
                (Ok(InPlaceRangeOutcome::Fallback), Err(_)) => {
                    assert!(apply_docx_operations(&fast, std::slice::from_ref(&op)).is_err(), "format Fallback should also err ({ctx})");
                }
                (Err(fe), Err(oe)) => {
                    assert_eq!(fe.code, oe.code, "format error code mismatch ({ctx}): fast={fe:?}, oracle={oe:?}");
                }
                (f, o) => {
                    panic!("format fast/oracle divergence ({ctx}): op={op:?}, fast={f:?}, oracle_ok={}", o.is_ok());
                }
            }
        }

        // Periodically run full export + model differential assertion.
        if step % check_every == 0 || step + 1 == steps_per_sequence {
            assert_docs_identical(&fast, &oracle, &ctx);
            let exported = export_docx(&fast).unwrap();
            assert_untouched_parts_identical(original_bytes, &exported, &ctx);
            assert_eq!(fast.locked_source().unwrap(), original_locked, "a locked part changed ({ctx})");
            assert_eq!(fixed_parts(&document_xml(&exported)), original_fixed, "a drawing, note mark or content control changed ({ctx})");
            if let Some(s) = sentinel {
                assert!(document_xml(&exported).contains(s), "untouched sentinel paragraph bytes mutated ({ctx})");
            }
        }
    }

    // Unwind ALL undo steps back to the initial state and verify exact original bytes!
    while let Some(fstep) = fast_undo.pop() {
        let prev_oracle = oracle_undo.pop().unwrap();
        oracle = prev_oracle;
        match fstep {
            FastStep::Text { inverse, newly_invalidated, revision } => {
                fast.restore_text_patch_in_place(&inverse, &newly_invalidated, revision).unwrap().unwrap();
            }
            FastStep::Range { inverse } => {
                fast.restore_range_in_place(inverse).unwrap();
            }
            FastStep::Snapshot(prev_fast) => {
                fast = *prev_fast;
            }
        }
    }
    let unwind_ctx = format!("{fx_name} seq={seq} full-unwind");
    assert_docs_identical(&fast, &oracle, &unwind_ctx);
    assert!(!fast.doc.modified, "document still modified after full unwind ({unwind_ctx})");
    assert_eq!(
        export_docx(&fast).unwrap(),
        original_bytes,
        "full unwind did not restore exact original .docx bytes ({unwind_ctx})"
    );
}

#[test]
fn differential_random_edit_sequences_match_full_rebuild_and_preserve_untouched_bytes() {
    let fixtures = build_rich_fixtures();
    // 18 random sequences per fixture = 108 total sequences x 36 operations = ~3,888 randomized steps.
    let sequences_per_fixture = 18usize;
    let steps_per_sequence = 36usize;
    let mut stats = DiffStats::default();

    for (fx_idx, (fx_name, original_bytes, sentinel)) in fixtures.iter().enumerate() {
        for seq in 0..sequences_per_fixture {
            let seed = (fx_idx as u64 + 1) * 10_000 + seq as u64 + 1;
            run_random_sequence(
                fx_name,
                original_bytes,
                Some(sentinel.as_str()),
                1, // Keep paragraph 0 (sentinel) untouched
                seed,
                seq,
                steps_per_sequence,
                3,
                &mut stats,
            );
        }
    }

    eprintln!(
        "differential summary: sequences={} fast_text={} fast_range={} fast_format={} undos={} redos={}",
        stats.sequences, stats.fast_text, stats.fast_range, stats.fast_format, stats.undos, stats.redos
    );
    assert!(stats.sequences >= 100);
    assert!(stats.fast_range > 400, "expected many fast structural edits, got {}", stats.fast_range);
    assert!(stats.fast_text > 300, "expected many fast text edits, got {}", stats.fast_text);
    assert!(stats.fast_format > 100, "expected many fast format edits, got {}", stats.fast_format);
    assert!(stats.undos > 200 && stats.redos > 150, "undos={} redos={}", stats.undos, stats.redos);
}

/// Permanent differential pass over every real-world Word fixture in
/// `tests/fixtures/word-fidelity/` and `markie-export/tests/goldens/`.
#[test]
fn differential_real_word_fidelity_and_export_corpus() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dirs = [
        manifest_dir.join("tests/fixtures/word-fidelity"),
        manifest_dir.join("../markie-export/tests/goldens"),
    ];
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    for dir in &dirs {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("docx") {
                    paths.push(p);
                }
            }
        }
    }
    paths.sort();
    assert!(!paths.is_empty(), "expected word-fidelity and golden .docx fixtures");

    let default_seqs = if cfg!(debug_assertions) { 2 } else { 12 };
    let default_steps = if cfg!(debug_assertions) { 16 } else { 28 };
    let check_every = if cfg!(debug_assertions) { 8 } else { 6 };
    let sequences_per_file: usize = std::env::var("MARKIE_DIFF_SEQS").ok().and_then(|s| s.parse().ok()).unwrap_or(default_seqs);
    let steps_per_sequence = default_steps;
    let mut stats = DiffStats::default();
    let mut locked_files = 0usize;

    for (fx_idx, path) in paths.iter().enumerate() {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("fixture.docx");
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let doc = open(&bytes);
        assert!(doc.can_edit, "{name} opens read-only: {:?}", doc.diagnostics);
        locked_files += usize::from(!doc.locked_source().unwrap().is_empty());
        for seq in 0..sequences_per_file {
            let seed = (fx_idx as u64 + 1) * 10_000 + seq as u64 + 1;
            run_random_sequence(name, &bytes, None, 0, seed, seq, steps_per_sequence, check_every, &mut stats);
        }
    }

    eprintln!(
        "real corpus summary: files={} with locked parts={} sequences={} fast_text={} fast_range={} fast_format={} undos={} redos={}",
        paths.len(),
        locked_files,
        stats.sequences,
        stats.fast_text,
        stats.fast_range,
        stats.fast_format,
        stats.undos,
        stats.redos
    );
    assert!(locked_files >= 15, "expected at least 15 fixtures with locked parts, got {locked_files}");
    assert!(stats.fast_range > 100, "expected many fast structural edits across real corpus, got {}", stats.fast_range);
    assert!(stats.fast_format > 30, "expected many fast format edits across real corpus, got {}", stats.fast_format);
}

/// Deleting a level-0 bullet between two level-1 decimal items must not leave
/// the following decimal item's `list_number` stale at 1 (must become 2).
#[test]
fn bullet_deletion_updates_following_numbered_list_counter() {
    let numbering_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="&#x2022;"/></w:lvl><w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%2."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
    );
    let body = concat!(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>x</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Plain1</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>A</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Plain2</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>y</w:t></w:r></w:p>"#,
    );
    let original = fixture(|e| {
        docx_fixture::body(e, body);
        e.push(ZipEntry::new("word/numbering.xml", numbering_xml.clone()));
        e.push(ZipEntry::new(
            "word/_rels/document.xml.rels",
            format!(r#"<Relationships xmlns="{REL}"><Relationship Id="rId1" Type="{R}/numbering" Target="numbering.xml"/></Relationships>"#),
        ));
        change_xml(e, "[Content_Types].xml", |x| {
            x.replace(
                "</Types>",
                r#"<Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#,
            )
        });
    });

    let mut fast = open(&original);
    let oracle = open(&original);
    assert!(fast.can_edit);
    assert_eq!(fast.doc.paragraphs[0].list_number, Some(1));
    assert_eq!(fast.doc.paragraphs[2].list_kind, Some(ListKind::Bullet));
    assert_eq!(fast.doc.paragraphs[4].list_number, Some(1));
    assert_eq!(fast.doc.paragraphs[4].display.marker.as_ref().map(|m| m.text.as_str()), Some("1."));

    // Select from end of "Plain1" to start of "Plain2" (removing level-0 bullet "A").
    let range = TextRange {
        anchor: TextPosition { paragraph_id: fast.doc.paragraphs[1].id.clone(), offset: 6 },
        focus: TextPosition { paragraph_id: fast.doc.paragraphs[3].id.clone(), offset: 0 },
    };
    let outcome = fast.replace_range_in_place(&range, "").unwrap();
    assert!(
        matches!(outcome, InPlaceRangeOutcome::Fallback),
        "deleting a bullet before a numbered item must fall back so following counters recompute"
    );
    let rebuilt_fast = replace_docx_range(&fast, &range, "").unwrap().document;
    let rebuilt_oracle = replace_docx_range(&oracle, &range, "").unwrap().document;
    assert_eq!(rebuilt_fast.doc.paragraphs[2].text, "y");
    assert_eq!(rebuilt_fast.doc.paragraphs[2].list_number, Some(2));
    assert_eq!(rebuilt_fast.doc.paragraphs[2].display.marker.as_ref().map(|m| m.text.as_str()), Some("2."));
    assert_docs_identical(&rebuilt_fast, &rebuilt_oracle, "bullet deletion updates following decimal counter");

    // Plain-paragraph edit before "y" (not touching any list item) STILL stays on the fast path!
    let plain_enter = TextRange {
        anchor: TextPosition { paragraph_id: fast.doc.paragraphs[1].id.clone(), offset: 3 },
        focus: TextPosition { paragraph_id: fast.doc.paragraphs[1].id.clone(), offset: 3 },
    };
    let plain_outcome = fast.replace_range_in_place(&plain_enter, "\n").unwrap();
    assert!(matches!(plain_outcome, InPlaceRangeOutcome::Applied(_)), "plain paragraph split before a list stays fast");
    let oracle_plain = replace_docx_range(&oracle, &plain_enter, "\n").unwrap().document;
    assert_docs_identical(&fast, &oracle_plain, "plain paragraph split before numbered list");
}

/// On error, `restore_range_in_place` returns the original `DocxRangeDelta`
/// intact so the caller can put it back on the undo/redo stack.
#[test]
fn restore_range_in_place_returns_delta_on_error() {
    let original = export(&create_docx("Alpha\nBeta\nGamma").unwrap());
    let mut doc = open(&original);
    let range = TextRange {
        anchor: TextPosition { paragraph_id: doc.doc.paragraphs[2].id.clone(), offset: 2 },
        focus: TextPosition { paragraph_id: doc.doc.paragraphs[2].id.clone(), offset: 2 },
    };
    let InPlaceRangeOutcome::Applied(patch) = doc.replace_range_in_place(&range, "\n").unwrap() else {
        panic!("expected fast split");
    };
    let delta = patch.inverse;

    // Applying that delta against a shorter unrelated document must fail AND return the delta.
    let mut shorter = open(&export(&create_docx("Only one").unwrap()));
    let err = shorter.restore_range_in_place(delta).expect_err("mismatched delta must error");
    let (returned_delta, office_err) = *err;
    assert_eq!(office_err.code, "invalid-edit");
    // The returned delta still cleanly restores `doc` back to its exact original state!
    doc.restore_range_in_place(returned_delta).unwrap();
    assert_eq!(export_docx(&doc).unwrap(), original);
}

#[test]
fn word_saved_derived_markers_in_place_typing_and_undo_keep_untouched_and_original_bytes() {
    let body = r#"<w:p><w:proofErr w:type="spellStart"/><w:r><w:t>First</w:t><w:lastRenderedPageBreak/><w:t xml:space="preserve"> split</w:t></w:r><w:proofErr w:type="spellEnd"/></w:p><w:p><w:proofErr w:type="gramStart"/><w:r><w:t>Untouched</w:t><w:lastRenderedPageBreak/></w:r><w:proofErr w:type="gramEnd"/></w:p>"#;
    let original = fixture(|e| {
        docx_fixture::body(e, body);
        e.push(ZipEntry::new("custom/meta.bin", vec![1, 2, 3, 4]));
        change_xml(e, "[Content_Types].xml", |x| {
            x.replace("</Types>", r#"<Default Extension="bin" ContentType="application/octet-stream"/></Types>"#)
        });
    });

    let mut fast = open(&original);
    let oracle = open(&original);
    let r0 = fast.doc.paragraphs[0].runs[0].id.clone();

    // First key in Word-saved paragraph with proofErr + cache_split lastRenderedPageBreak.
    let p1 = fast.replace_text_in_place(&edit(&r0, "First split!")).unwrap().unwrap();
    assert_eq!(p1.newly_invalidated, vec![0]);
    let oracle1 = replace_docx_text(&oracle, &edit(&r0, "First split!")).unwrap();
    assert_docs_identical(&fast, &oracle1, "first key on Word-saved cache_split para");

    // Untouched paragraph 1 still retains its exact proofErr + lastRenderedPageBreak XML!
    let xml1 = document_xml(&export_docx(&fast).unwrap());
    assert!(xml1.contains(r#"<w:p><w:proofErr w:type="gramStart"/><w:r><w:t>Untouched</w:t><w:lastRenderedPageBreak/></w:r><w:proofErr w:type="gramEnd"/></w:p>"#));

    // Second key in same paragraph does NOT re-invalidate.
    let p2 = fast.replace_text_in_place(&edit(&r0, "First split!!")).unwrap().unwrap();
    assert!(p2.newly_invalidated.is_empty());

    // Undo second key -> still invalidated, matches oracle1.
    fast.restore_text_patch_in_place(&p2.inverse, &p2.newly_invalidated, p2.previous_revision).unwrap().unwrap();
    assert_docs_identical(&fast, &oracle1, "undo second key on Word-saved para");

    // Undo first key -> un-invalidates paragraph 0 and restores exact original bytes!
    let redo1 = fast.restore_text_patch_in_place(&p1.inverse, &p1.newly_invalidated, p1.previous_revision).unwrap().unwrap();
    assert!(!fast.doc.modified);
    assert_eq!(export_docx(&fast).unwrap(), original);

    // Redo first key -> re-invalidates paragraph 0 and matches oracle1!
    let undo1_again = fast.restore_text_patch_in_place(&redo1.inverse, &[], redo1.previous_revision).unwrap().unwrap();
    assert_eq!(undo1_again.newly_invalidated, vec![0]);
    assert_docs_identical(&fast, &oracle1, "redo first key on Word-saved para");
}

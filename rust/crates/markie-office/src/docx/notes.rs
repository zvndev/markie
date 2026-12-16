//! Footnotes and endnotes as the Word view shows them before it has pages
//! (ENG-9524): each mark's number in the text, and each note's paragraphs,
//! footnotes then endnotes, at the end of the sheet. Page view sets each
//! footnote at the foot of the page that holds its mark (ENG-9525).
//!
//! Display only, like display.rs. A file with notes opens read-only (its
//! runs hold `w:footnoteReference`, which the editing reader does not take),
//! and nothing here is written back. Each reader is lenient: a part that does
//! not parse costs the notes, not the file.

use super::display::{format_number, paragraph_display, run_display};
use super::edit::{docx_inline_text, is_word, own, val, word_child};
use super::parts::{StyleResolver, docx_part_source, read_docx_run_style, related_docx_part};
use super::{State, runs_once};
use crate::model::{Note, NoteKind, NoteReference, Paragraph, Run};
use crate::xml::{XmlElement, parse_xml, xml_descendants};
use std::collections::HashMap;

/// The largest start number taken from a file, as Word's own lists allow.
const LARGEST_START: u32 = 32767;

const KINDS: [(NoteKind, &str, &str); 2] = [(NoteKind::Footnote, "footnote", "footnotes"), (NoteKind::Endnote, "endnote", "endnotes")];

fn element(kind: NoteKind) -> &'static str {
    if kind == NoteKind::Footnote { "footnote" } else { "endnote" }
}

/// The mark each note's reference draws, numbered in the order the
/// references appear, in the format the settings or the last section set.
#[derive(Default)]
pub(crate) struct NoteMarks {
    marks: HashMap<(bool, String), String>,
    /// Each referenced note once, in order of its first reference.
    order: Vec<(NoteKind, String)>,
    /// Where each note's first reference starts in the document part.
    starts: HashMap<(bool, String), usize>,
}

impl NoteMarks {
    pub(crate) fn read(state: &State, root: &XmlElement) -> NoteMarks {
        let settings = related_docx_part(state, "settings").ok().flatten().and_then(|name| docx_part_source(state, &name).ok().flatten()).and_then(|s| parse_xml(&s).ok());
        let section = word_child(Some(root), "body").and_then(|body| body.children.iter().rev().find(|n| is_word(n, "sectPr")));
        let mut out = NoteMarks::default();
        let mut counters: HashMap<bool, (u32, String)> = HashMap::new();
        for (kind, name, _) in KINDS {
            let properties = format!("{name}Pr");
            // The last section's own setting wins over the document's.
            let layers = [settings.as_ref().and_then(|s| word_child(Some(s), &properties)), section.and_then(|s| word_child(Some(s), &properties))];
            let format = layers.iter().rev().find_map(|l| val(word_child(*l, "numFmt"))).unwrap_or(if kind == NoteKind::Footnote { "decimal" } else { "lowerRoman" });
            // Held to a number a mark can show: a file may ask for any.
            let start: u32 = layers.iter().rev().find_map(|l| val(word_child(*l, "numStart")).and_then(|v| v.parse().ok())).unwrap_or(1).min(LARGEST_START);
            counters.insert(kind == NoteKind::Footnote, (start, format.to_string()));
        }
        for node in xml_descendants(root) {
            let kind = if is_word(node, "footnoteReference") {
                NoteKind::Footnote
            } else if is_word(node, "endnoteReference") {
                NoteKind::Endnote
            } else {
                continue;
            };
            let Some(id) = own(Some(node), "id") else { continue };
            let key = (kind == NoteKind::Footnote, id.to_string());
            if out.marks.contains_key(&key) {
                continue;
            }
            // A custom mark is the text that follows it, and takes no number.
            let custom = own(Some(node), "customMarkFollows").is_some_and(|v| !matches!(v, "0" | "false" | "off"));
            let mark = if custom {
                String::new()
            } else {
                let (next, format) = counters.get_mut(&key.0).expect("both kinds");
                let mark = format_number(*next, format);
                *next = next.saturating_add(1);
                mark
            };
            out.starts.insert(key.clone(), node.start);
            out.marks.insert(key, mark);
            out.order.push((kind, id.to_string()));
        }
        out
    }

    /// The mark a run draws for its note reference, if it holds one.
    pub(crate) fn mark_in(&self, run: &XmlElement) -> Option<String> {
        run.children.iter().find_map(|c| {
            let footnote = is_word(c, "footnoteReference");
            if !footnote && !is_word(c, "endnoteReference") {
                return None;
            }
            self.marks.get(&(footnote, own(Some(c), "id")?.to_string())).cloned()
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

/// The referenced notes, footnotes first, and their paragraphs. Paragraph
/// ids start `note~`, so they never meet the body's. `reference` finds the
/// body paragraph and byte a reference starting at a document offset sits in.
pub(crate) fn read_notes(state: &State, resolver: &StyleResolver, marks: &NoteMarks, reference: &dyn Fn(usize) -> Option<NoteReference>) -> (Vec<Note>, Vec<Paragraph>) {
    let mut notes = Vec::new();
    let mut paragraphs = Vec::new();
    if marks.is_empty() {
        return (notes, paragraphs);
    }
    for (kind, name, part) in KINDS {
        let Some(root) = related_docx_part(state, part).ok().flatten().and_then(|n| docx_part_source(state, &n).ok().flatten()).and_then(|s| parse_xml(&s).ok()) else { continue };
        let by_id: HashMap<&str, &XmlElement> = root.children.iter().filter(|n| is_word(n, element(kind))).filter_map(|n| Some((own(Some(n), "id")?, n))).collect();
        for (_, id) in marks.order.iter().filter(|(k, _)| *k == kind) {
            let Some(note) = by_id.get(id.as_str()) else { continue };
            let key = (kind == NoteKind::Footnote, id.clone());
            let mark = marks.marks.get(&key).cloned().unwrap_or_default();
            let mut ids = Vec::new();
            for (k, p) in note.children.iter().filter(|n| is_word(n, "p")).enumerate() {
                let paragraph = note_paragraph(resolver, p, format!("note~{name}~{id}~{k}"), &mark);
                ids.push(paragraph.id.clone());
                paragraphs.push(paragraph);
            }
            let reference = marks.starts.get(&key).and_then(|&at| reference(at));
            notes.push(Note { kind, mark, paragraph_ids: ids, reference });
        }
    }
    (notes, paragraphs)
}

fn note_paragraph(resolver: &StyleResolver, p: &XmlElement, id: String, mark: &str) -> Paragraph {
    let ppr = word_child(Some(p), "pPr");
    let style_id = val(word_child(ppr, "pStyle")).map(str::to_string);
    let inherited = resolver.paragraph(style_id.as_deref());
    let runs: Vec<Run> = runs_once(p)
        .into_iter()
        .enumerate()
        .map(|(j, r)| {
            let props = word_child(Some(r), "rPr");
            let character = val(word_child(props, "rStyle"));
            let text = docx_inline_text(r, false);
            let style = read_docx_run_style(props);
            let resolved = resolver.run_with(&[], style_id.as_deref(), character, &style, props, &text);
            let mut display = run_display(resolver, &[], style_id.as_deref(), character, props);
            // The note's own number, where `w:footnoteRef` stands in the note.
            if r.children.iter().any(|c| is_word(c, "footnoteRef") || is_word(c, "endnoteRef")) {
                display.note_mark = Some(mark.to_string());
            }
            Run { id: format!("{id}:r{j}"), text, style, resolved_style: Some(resolved), can_edit: false, hyperlink_id: None, target: None, page_breaks: vec![], display }
        })
        .collect();
    let mut layers = resolver.paragraph_layers(style_id.as_deref(), &[]);
    layers.extend(ppr);
    let spacing = word_child(ppr, "spacing");
    let number = |name: &str, divisor: f64| own(spacing, name).and_then(|t| t.parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0).map(|v| v / divisor);
    let rule = own(spacing, "lineRule");
    let text: String = runs.iter().map(|r| r.text.as_str()).collect();
    Paragraph {
        id,
        original_text: Some(text.clone()),
        original_runs: Some(runs.clone()),
        text,
        alignment: val(word_child(ppr, "jc")).map(str::to_string).or(inherited.alignment.flatten()),
        spacing_before_points: number("before", 20.0).or(inherited.spacing_before_points.flatten()),
        spacing_after_points: number("after", 20.0).or(inherited.spacing_after_points.flatten()),
        line_spacing_multiple: if rule.is_none_or(|r| r == "auto") { number("line", 240.0).or(inherited.line_spacing_multiple.flatten()) } else { None },
        style_id,
        runs,
        display: paragraph_display(&layers, resolver.theme()),
        ..Default::default()
    }
}

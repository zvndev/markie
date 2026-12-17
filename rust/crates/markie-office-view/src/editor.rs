//! The editing model behind the Word page view. No GPUI: every rule here is
//! unit tested. Ported from `word-document-editor.tsx`, `word-input.ts` and
//! `word-selection.ts`.
//!
//! The engine is the truth. Typing inside one paragraph becomes run text edits
//! (`replace_rich_text`), so untouched runs keep their XML. Paragraph breaks,
//! joins and cross-paragraph edits go through the engine's source-preserving
//! range edit, which only DOCX has. RTF and ODT split paragraphs with
//! replace-paragraph and insert-paragraph, as the Electron editor does.
//!
//! Every offset here is a UTF-8 byte offset into `Paragraph::text`, on a
//! grapheme boundary. The view converts to UTF-16 only at the platform edge.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_STRUCTURE_GENERATION: AtomicU64 = AtomicU64::new(1);

fn fresh_structure_generation() -> u64 {
    NEXT_STRUCTURE_GENERATION.fetch_add(1, Ordering::Relaxed)
}

use markie_office::docx::{DocxRangeDelta, DocxRangePatch, InPlaceRangeOutcome, inspect_docx_bitmap};
use markie_office::model::*;
use markie_office::rich_document::{
    Capabilities, OfficeDocument, apply_rich_operations, export_rich_document, replace_rich_range, replace_rich_text,
    rich_capabilities,
};

use crate::text::{next_boundary, prev_boundary, snap_back};

const UNDO_LIMIT: usize = 1000;
const HISTORY_MEMORY_LIMIT: usize = 256 * 1024 * 1024;
const EDIT_LOG_LIMIT: usize = 128;

/// An incremental document change recorded by `WordEditor` so views can update
/// touched blocks and caches without rebuilding the whole sheet.
#[derive(Clone, Debug)]
pub enum IncrementalEdit {
    /// In-place run-text edit touching these live paragraph IDs.
    Text(Vec<String>),
    /// In-place structural DOCX splice replacing `old_count` paragraphs at
    /// `first` with `new_count` paragraphs.
    ParagraphSplice {
        first: usize,
        old_count: usize,
        new_count: usize,
        body_block_first: Option<usize>,
        table_id: Option<String>,
        removed_ids: Vec<String>,
        inserted_ids: Vec<String>,
        changed_neighbor_ids: Vec<String>,
    },
}

/// Pictures larger than this are refused before decoding, as in Electron.
pub const MAX_PICTURE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeleteDirection {
    Backward,
    Forward,
}

#[derive(Clone, Debug)]
enum OpenGroup {
    Closed,
    Typing {
        last_was_separator: bool,
        expected_caret: TextPosition,
    },
    Deleting {
        direction: DeleteDirection,
        last_was_separator: bool,
        expected_caret: TextPosition,
    },
}

#[derive(Clone, Copy, Debug)]
enum EditIntent {
    Typing {
        was_collapsed: bool,
        first_is_word: bool,
        last_was_separator: bool,
    },
    Deleting {
        direction: DeleteDirection,
        deleted_is_word: bool,
    },
    Standalone,
}

enum HistoryOp {
    Snapshot(Box<OfficeDocument>),
    /// An in-place DOCX run-text edit: `inverse` restores the prior run text,
    /// `newly_invalidated` lists base paragraphs whose derived caches were
    /// stripped on this edit, and `revision` restores `doc.revision`.
    TextDelta {
        inverse: Vec<TextEdit>,
        newly_invalidated: Vec<usize>,
        revision: u64,
    },
    /// An in-place structural DOCX range edit (split, join, selection delete,
    /// multiline paste) and its compact reversible delta.
    RangeDelta(Box<DocxRangeDelta>),
}

fn office_doc_approx_bytes_dedup(doc: &OfficeDocument, seen: &mut HashSet<usize>) -> usize {
    match doc {
        OfficeDocument::Docx(d) => d.approx_bytes_dedup(seen),
        OfficeDocument::Rtf(_) | OfficeDocument::Odt(_) => {
            let mut bytes = std::mem::size_of::<OfficeDocument>()
                + doc.text.len()
                + doc.original_text.as_ref().map_or(0, String::len)
                + doc.paragraphs.len() * std::mem::size_of::<Paragraph>();
            for p in &doc.paragraphs {
                bytes += p.id.len() + p.text.len() + p.runs.len() * std::mem::size_of::<Run>();
                for r in &p.runs {
                    bytes += r.id.len() + r.text.len();
                }
            }
            bytes
        }
    }
}

impl HistoryOp {
    fn delta_bytes(&self) -> usize {
        match self {
            HistoryOp::Snapshot(_) => 0,
            HistoryOp::TextDelta { inverse, newly_invalidated, .. } => {
                std::mem::size_of::<Self>()
                    + inverse.iter().map(|e| std::mem::size_of::<TextEdit>() + e.run_id.len() + e.text.len()).sum::<usize>()
                    + newly_invalidated.len() * std::mem::size_of::<usize>()
            }
            HistoryOp::RangeDelta(delta) => std::mem::size_of::<Self>() + delta.approx_bytes(),
        }
    }

    fn is_snapshot(&self) -> bool {
        matches!(self, HistoryOp::Snapshot(_))
    }
}

struct HistoryStep {
    ops: Vec<HistoryOp>,
    before_anchor: TextPosition,
    before_focus: TextPosition,
    after_anchor: TextPosition,
    after_focus: TextPosition,
    before_generation: u64,
    after_generation: u64,
    delta_bytes: usize,
    snapshot_count: usize,
}

impl HistoryStep {
    fn new(
        op: HistoryOp,
        before_anchor: TextPosition,
        before_focus: TextPosition,
        after_anchor: TextPosition,
        after_focus: TextPosition,
        before_generation: u64,
        after_generation: u64,
    ) -> Self {
        let delta_bytes = std::mem::size_of::<Self>() + op.delta_bytes();
        let snapshot_count = usize::from(op.is_snapshot());
        Self {
            ops: vec![op],
            before_anchor,
            before_focus,
            after_anchor,
            after_focus,
            before_generation,
            after_generation,
            delta_bytes,
            snapshot_count,
        }
    }

    fn recompute_metrics(&mut self) {
        self.delta_bytes = std::mem::size_of::<Self>() + self.ops.iter().map(HistoryOp::delta_bytes).sum::<usize>();
        self.snapshot_count = self.ops.iter().filter(|op| op.is_snapshot()).count();
    }

    /// Append `op` into this compound step, compacting adjacent `TextDelta`s or
    /// adjacent `Snapshot`s so typing a word stays O(1) in history memory.
    /// Returns `(delta_bytes_change, snapshot_count_change)`.
    fn push_op(&mut self, op: HistoryOp, forward_text_edits: Option<&[TextEdit]>) -> (isize, isize) {
        let old_bytes = self.delta_bytes;
        let old_snaps = self.snapshot_count;
        match (self.ops.last_mut(), op) {
            (
                Some(HistoryOp::TextDelta { inverse: prev_inv, newly_invalidated: prev_inval, .. }),
                HistoryOp::TextDelta { inverse, newly_invalidated, revision },
            ) => {
                // Keep a separate op in the rare case where the new edit returns a run
                // to the exact pre-step text (e.g., selecting "ab" and retyping "ab"),
                // so Undo still restores revision & derived-cache invalidation cleanly.
                let restores_initial = forward_text_edits.is_some_and(|fwd| {
                    prev_inv.iter().any(|prev_e| fwd.iter().any(|fe| fe.run_id == prev_e.run_id && fe.text == prev_e.text))
                });
                if restores_initial {
                    self.ops.push(HistoryOp::TextDelta { inverse, newly_invalidated, revision });
                } else {
                    for edit in inverse {
                        if !prev_inv.iter().any(|e| e.run_id == edit.run_id) {
                            prev_inv.push(edit);
                        }
                    }
                    for b in newly_invalidated {
                        if !prev_inval.contains(&b) {
                            prev_inval.push(b);
                        }
                    }
                }
            }
            (Some(HistoryOp::Snapshot(_)), HistoryOp::Snapshot(_)) => {
                // The earlier snapshot already captures the state before this step began.
            }
            (_, op) => {
                self.ops.push(op);
            }
        }
        self.recompute_metrics();
        (self.delta_bytes as isize - old_bytes as isize, self.snapshot_count as isize - old_snaps as isize)
    }
}

fn is_word_grapheme(grapheme: &str) -> bool {
    grapheme.chars().any(char::is_alphanumeric)
}

fn first_grapheme(text: &str) -> &str {
    if text.is_empty() { "" } else { &text[..next_boundary(text, 0)] }
}

fn last_grapheme(text: &str) -> &str {
    if text.is_empty() { "" } else { &text[prev_boundary(text, text.len())..] }
}

fn typing_intent(text: &str, was_collapsed: bool) -> EditIntent {
    if text.is_empty() || text.contains('\n') {
        return EditIntent::Standalone;
    }
    EditIntent::Typing {
        was_collapsed,
        first_is_word: is_word_grapheme(first_grapheme(text)),
        last_was_separator: !is_word_grapheme(last_grapheme(text)),
    }
}

/// A value shared by every selected run, or a mix.
#[derive(Clone, Debug, PartialEq)]
pub enum Common<T> {
    Nothing,
    Mixed,
    Value(T),
}

impl<T: PartialEq + Clone> Common<T> {
    fn of(values: impl IntoIterator<Item = T>) -> Self {
        let mut out = Common::Nothing;
        for value in values {
            out = match out {
                Common::Nothing => Common::Value(value),
                Common::Value(v) if v == value => Common::Value(v),
                _ => return Common::Mixed,
            };
        }
        out
    }
    pub fn value(&self) -> Option<&T> {
        match self {
            Common::Value(v) => Some(v),
            _ => None,
        }
    }
}

/// What the Format menu and the font tool show for the selection.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionFormat {
    pub bold: Common<bool>,
    pub italic: Common<bool>,
    pub underline: Common<bool>,
    pub font_family: Common<Option<String>>,
    pub font_size_points: Common<Option<f64>>,
    pub color: Common<Option<String>>,
}

/// The dialogs opened from the menus. The view shows them as a side panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Font,
    Picture,
    Table,
    Link,
    Page,
    Spacing,
    Review,
    Find,
}

impl Tool {
    pub fn title(self) -> &'static str {
        match self {
            Tool::Font => "Font",
            Tool::Picture => "Picture",
            Tool::Table => "Table",
            Tool::Link => "Link and Page Breaks",
            Tool::Page => "Page Setup",
            Tool::Spacing => "Paragraph Spacing",
            Tool::Review => "Document Review",
            Tool::Find => "Find and Replace",
        }
    }
}

/// What a menu command asks the view to do after the model has run it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Ignored,
    Open(Tool),
}

pub struct WordEditor {
    doc: OfficeDocument,
    generation: u64,
    next_generation: u64,
    saved_generation: u64,
    /// Monotonic counter bumped on full-rebuild structural changes (formatting,
    /// tables, pictures, breaks, or snapshot undo/redo). Unchanged across
    /// in-place DOCX run-text edits and in-place paragraph splices.
    structure_generation: u64,
    /// Monotonic counter bumped on in-place paragraph splices (Enter,
    /// Backspace/Delete joins, selection deletes, and their delta undo/redo).
    splice_seq: u64,
    /// Monotonic sequence number for all incremental edits (both run-text edits
    /// and in-place paragraph splices, including delta undo/redo).
    text_seq: u64,
    /// Recent `(text_seq, IncrementalEdit)` entries for incremental view
    /// updates; cleared on full structural rebuilds.
    edit_log: VecDeque<(u64, IncrementalEdit)>,
    /// Lazily cached `(word_count, utf16_len)` of `doc.text`, updated in O(1)
    /// across in-place text and splice edits and invalidated on snapshots.
    stats: Cell<Option<(usize, usize)>>,
    pub anchor: TextPosition,
    pub focus: TextPosition,
    undo: VecDeque<HistoryStep>,
    redo: VecDeque<HistoryStep>,
    open_group: OpenGroup,
    delta_history_bytes: usize,
    snapshot_op_count: usize,
    history_bytes: usize,
    history_memory_limit: usize,
    /// Review: edits inside a paragraph become tracked text changes.
    pub tracking: bool,
    pub review_author: String,
    /// Review: show text with tracked insertions rejected. Read-only.
    pub original_view: bool,
    /// The last refused change, shown in a banner until the next good edit.
    pub error: Option<String>,
    /// The host forces read-only (a DOC text view, for example).
    pub host_read_only: bool,
    /// Each paragraph's index by id, for the document as it is now. The page
    /// view looks paragraphs up for every block it draws, and a linear search
    /// made that grow with the square of the document (ENG-9512).
    index: RefCell<ParagraphIndex>,
}

/// `paragraph_index`'s map and the `(structure_generation, splice_seq)` it was
/// built or incrementally updated for.
#[derive(Default)]
struct ParagraphIndex {
    key: Option<(u64, u64)>,
    map: HashMap<String, usize>,
    /// Paragraphs outside the body, and the `structure_generation` they were
    /// read for. An in-place edit changes none of them.
    asides: HashMap<String, Story>,
    asides_key: Option<u64>,
}

/// The run of text a paragraph belongs to. A text box's paragraphs sit among
/// the body's in `RichDocument::paragraphs`, and the notes' after them, but
/// the caret, a selection and Backspace stay in one story, as in Word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Story {
    Body,
    Footnotes,
    /// Set after the body's last line, where the caret walks on into them.
    Endnotes,
    /// The nth drawn shape with text.
    TextBox(usize),
}

impl Story {
    /// Whether the caret goes from one to the other by itself.
    pub fn flows_into(self, other: Story) -> bool {
        let place = |s: Story| if s == Story::Endnotes { Story::Body } else { s };
        place(self) == place(other)
    }
}

/// What the person is told when a change would touch a part Markie only shows.
const LOCKED: &str = "Markie can\u{2019}t edit this part of the file yet. It stays as it is.";

/// The one quiet line that tells the person what stays as it is, or `None`
/// when all of the file can be edited.
pub fn locked_note(doc: &RichDocument) -> Option<String> {
    let notes = |kind| doc.notes.iter().any(|n| n.kind == kind);
    let name = |kind: &LockedContent| match kind {
        LockedContent::CoverPage => "the cover page",
        LockedContent::TableOfContents => "the table of contents",
        LockedContent::TextBox => "text boxes",
        LockedContent::Shape => "shapes",
        LockedContent::Picture => "some pictures",
        LockedContent::Chart => "charts",
        LockedContent::Diagram => "diagrams",
        LockedContent::EmbeddedObject => "embedded objects",
        LockedContent::Note if !notes(NoteKind::Endnote) => "footnotes",
        LockedContent::Note if !notes(NoteKind::Footnote) => "endnotes",
        LockedContent::Note => "footnotes and endnotes",
        LockedContent::Table => "some tables",
        LockedContent::Equation => "equations",
        LockedContent::HiddenText => "hidden text",
        LockedContent::TrackedChange => "some tracked changes",
        LockedContent::Other => "some other parts",
    };
    let names: Vec<&str> = doc.locked.iter().map(name).collect();
    let (last, rest) = names.split_last()?;
    let list = if rest.is_empty() { last.to_string() } else { format!("{}{} {last}", rest.join(", "), if rest.len() > 1 || rest[0].contains(" and ") { ", and" } else { " and" }) };
    let mut letters = list.chars();
    let list: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
    Some(format!("{list} can\u{2019}t be edited in Markie yet and will be saved unchanged. You can edit everything else."))
}

/// Each paragraph outside the body, with its story.
fn read_asides(doc: &RichDocument) -> HashMap<String, Story> {
    let mut asides = HashMap::new();
    for note in &doc.notes {
        let story = if note.kind == NoteKind::Footnote { Story::Footnotes } else { Story::Endnotes };
        asides.extend(note.paragraph_ids.iter().map(|id| (id.clone(), story)));
    }
    let boxes = doc.floats.iter().flat_map(|f| &f.shapes).filter_map(|s| s.text.as_ref());
    for (n, text) in boxes.enumerate() {
        let mut blocks: Vec<&Block> = text.blocks.iter().collect();
        while let Some(block) = blocks.pop() {
            match block {
                Block::Paragraph(id) => {
                    asides.insert(id.clone(), Story::TextBox(n));
                }
                Block::Table(id) => {
                    for cell in doc.tables.iter().filter(|t| &t.id == id).flat_map(|t| &t.rows).flat_map(|r| &r.cells) {
                        asides.extend(cell.paragraph_ids.iter().map(|id| (id.clone(), Story::TextBox(n))));
                        blocks.extend(&cell.blocks);
                    }
                }
            }
        }
    }
    asides
}

fn message(error: markie_office::OfficeError) -> String {
    error.message
}

fn splice(text: &str, start: usize, end: usize, insert: &str) -> String {
    format!("{}{}{}", &text[..start], insert, &text[end..])
}

fn takes_typing(run: &Run) -> bool {
    run.can_edit && run.hyperlink_id.is_none() && run.page_breaks.is_empty()
}

/// The run that takes text typed at a caret, and where its own text starts:
/// the one after the caret, else the one right before it.
fn caret_input_run(runs: &[Run], caret: usize) -> Option<(usize, usize)> {
    let mut at = 0;
    let mut before = None;
    for (index, run) in runs.iter().enumerate() {
        let end = at + run.text.len();
        if at <= caret && caret < end {
            return if takes_typing(run) { Some((index, at)) } else { before };
        }
        // A run before a note mark or a picture at the caret is not next to it.
        if !takes_typing(run) {
            before = None;
        } else if end == caret && before.is_none() {
            before = Some((index, at));
        }
        at = end;
    }
    before.filter(|_| at == caret)
}

/// Private input adapter, ported from `word-input.ts`: the run text edits that
/// replace `start..end` of a paragraph with `text`, and the caret after.
/// Source-owned runs stay authoritative; a run that is protected, linked or
/// holds a page break is refused rather than rewritten. At a caret beside such
/// a run the text goes in the run on its other side, and with none there, as
/// after a closing note mark, it is refused too and left to the engine.
pub fn paragraph_input(paragraph: &Paragraph, start: usize, end: usize, text: &str) -> Result<(Vec<TextEdit>, usize), String> {
    let refuse = || Err("This input cannot safely edit the selected text. Select editable text within one paragraph.".to_string());
    let value = &paragraph.text;
    if start > end || end > value.len() || text.contains(['\r', '\n', '\t']) || !paragraph.revision_ids.is_empty() {
        return refuse();
    }
    if snap_back(value, start) != start || snap_back(value, end) != end {
        return refuse();
    }
    if &value[start..end] == text {
        return Ok((Vec::new(), start + text.len()));
    }
    if start == end {
        let Some((index, at)) = caret_input_run(&paragraph.runs, start) else { return refuse() };
        let run = &paragraph.runs[index];
        return Ok((vec![TextEdit { run_id: run.id.clone(), text: splice(&run.text, start - at, start - at, text) }], start + text.len()));
    }
    let mut edits = Vec::new();
    let mut offset = 0;
    let mut inserted = false;
    for run in &paragraph.runs {
        let from = offset;
        let to = offset + run.text.len();
        offset = to;
        if from >= end || to <= start {
            continue;
        }
        if !takes_typing(run) {
            return refuse();
        }
        let head_end = start.saturating_sub(from).min(run.text.len());
        let tail_start = end.saturating_sub(from).min(run.text.len());
        let next = format!("{}{}{}", &run.text[..head_end], if inserted { "" } else { text }, &run.text[tail_start..]);
        inserted = true;
        if next != run.text {
            edits.push(TextEdit { run_id: run.id.clone(), text: next });
        }
    }
    if !inserted {
        return refuse();
    }
    Ok((edits, start + text.len()))
}

impl WordEditor {
    pub fn new(doc: OfficeDocument) -> Self {
        let start = TextPosition { paragraph_id: doc.paragraphs.first().map(|p| p.id.clone()).unwrap_or_default(), offset: 0 };
        WordEditor {
            doc,
            generation: 0,
            next_generation: 1,
            saved_generation: 0,
            structure_generation: fresh_structure_generation(),
            splice_seq: 0,
            text_seq: 0,
            edit_log: VecDeque::new(),
            stats: Cell::new(None),
            anchor: start.clone(),
            focus: start,
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            open_group: OpenGroup::Closed,
            delta_history_bytes: 0,
            snapshot_op_count: 0,
            history_bytes: 0,
            history_memory_limit: HISTORY_MEMORY_LIMIT,
            tracking: false,
            review_author: "You".into(),
            original_view: false,
            error: None,
            host_read_only: false,
            index: RefCell::default(),
        }
    }

    /// A document that differs from the file on disk, such as a restored
    /// recovery revision: dirty from the start, so Save writes it.
    pub fn new_unsaved(doc: OfficeDocument) -> Self {
        let mut editor = Self::new(doc);
        editor.saved_generation = editor.generation.wrapping_sub(1);
        editor
    }

    pub fn doc(&self) -> &OfficeDocument {
        &self.doc
    }

    /// Which version of the document this is: each edit makes a new one,
    /// and undo and redo bring an earlier one back.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Monotonic counter for full-rebuild structural changes (formatting,
    /// tables, pictures, breaks, or snapshot undo/redo). Unchanged across
    /// in-place DOCX run-text edits and paragraph splices.
    pub fn structure_generation(&self) -> u64 {
        self.structure_generation
    }

    /// Monotonic counter bumped on in-place paragraph splices (Enter,
    /// Backspace/Delete joins, selection deletes, and their delta undo/redo).
    pub fn splice_seq(&self) -> u64 {
        self.splice_seq
    }

    /// Monotonic sequence number for incremental edits (both run-text edits and
    /// paragraph splices).
    pub fn text_seq(&self) -> u64 {
        self.text_seq
    }

    /// Incremental edits applied since `since_seq`, in chronological order, or
    /// `None` if history wrapped or a full structural rebuild intervened.
    pub fn incremental_edits_since(&self, since_seq: u64) -> Option<Vec<IncrementalEdit>> {
        if since_seq == self.text_seq {
            return Some(Vec::new());
        }
        if since_seq > self.text_seq {
            return None;
        }
        let needed = (self.text_seq - since_seq) as usize;
        if needed > self.edit_log.len() {
            return None;
        }
        let start = self.edit_log.len() - needed;
        if self.edit_log.get(start).is_none_or(|(seq, _)| *seq != since_seq + 1) {
            return None;
        }
        Some(self.edit_log.iter().skip(start).map(|(_, edit)| edit.clone()).collect())
    }

    /// Paragraph indices changed by in-place run-text edits since `since_seq`,
    /// or `None` if history wrapped, a structural edit intervened, or a
    /// paragraph splice occurred since `since_seq`.
    pub fn paragraphs_changed_since(&self, since_seq: u64) -> Option<Vec<usize>> {
        let edits = self.incremental_edits_since(since_seq)?;
        let mut changed = Vec::new();
        for edit in edits {
            match edit {
                IncrementalEdit::Text(ids) => {
                    for id in ids {
                        changed.push(self.paragraph_index(&id)?);
                    }
                }
                IncrementalEdit::ParagraphSplice { .. } => return None,
            }
        }
        changed.sort_unstable();
        changed.dedup();
        Some(changed)
    }

    #[cfg(test)]
    pub(crate) fn undo_len(&self) -> usize {
        self.undo.len()
    }

    #[cfg(test)]
    pub(crate) fn redo_len(&self) -> usize {
        self.redo.len()
    }

    #[cfg(test)]
    pub(crate) fn history_bytes(&self) -> usize {
        self.history_bytes
    }

    #[cfg(test)]
    pub(crate) fn set_history_memory_limit(&mut self, bytes: usize) {
        self.history_memory_limit = bytes;
        self.enforce_history_limits();
    }

    pub fn rich(&self) -> &RichDocument {
        &self.doc
    }

    pub fn capabilities(&self) -> Capabilities {
        rich_capabilities(&self.doc)
    }

    pub fn is_docx(&self) -> bool {
        self.doc.format == Format::Docx
    }

    /// Unsaved changes since open or the last save.
    pub fn is_dirty(&self) -> bool {
        self.generation != self.saved_generation
    }

    pub fn mark_saved(&mut self) {
        self.saved_generation = self.generation;
        self.close_undo_group();
    }

    /// The bytes to save. An untouched or reverted document is its original file.
    pub fn export(&self) -> Result<Vec<u8>, String> {
        export_rich_document(&self.doc).map_err(message)
    }

    pub fn can_undo(&self) -> bool {
        self.can_mutate() && !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.can_mutate() && !self.redo.is_empty()
    }

    /// Whether edits may reach the engine right now.
    pub fn can_mutate(&self) -> bool {
        self.doc.can_edit && !self.original_view && !self.host_read_only
    }

    // ----- selection ------------------------------------------------------

    pub fn paragraph_index(&self, id: &str) -> Option<usize> {
        let key = (self.structure_generation, self.splice_seq);
        let mut index = self.index.borrow_mut();
        if index.key != Some(key) {
            index.map.clear();
            for (i, p) in self.doc.paragraphs.iter().enumerate() {
                // The first of two paragraphs with one id wins, as a search would find it.
                index.map.entry(p.id.clone()).or_insert(i);
            }
            index.key = Some(key);
        }
        index.map.get(id).copied()
    }

    pub fn paragraph(&self, id: &str) -> Option<&Paragraph> {
        self.paragraph_index(id).map(|i| &self.doc.paragraphs[i])
    }

    /// The story a paragraph belongs to.
    pub fn story(&self, id: &str) -> Story {
        let mut index = self.index.borrow_mut();
        if index.asides_key != Some(self.structure_generation) {
            index.asides = read_asides(&self.doc);
            index.asides_key = Some(self.structure_generation);
        }
        index.asides.get(id).copied().unwrap_or(Story::Body)
    }

    /// The paragraph after this one, or before it, in the same story.
    pub fn neighbor(&self, id: &str, forward: bool) -> Option<&Paragraph> {
        let (index, story) = (self.paragraph_index(id)?, self.story(id));
        let same = |p: &&Paragraph| self.story(&p.id).flows_into(story);
        if forward { self.doc.paragraphs[index + 1..].iter().find(same) } else { self.doc.paragraphs[..index].iter().rev().find(same) }
    }

    /// The selected paragraphs, in order and in the selection's own story,
    /// with the index of the first and last of them.
    fn selected_paragraphs(&self) -> Vec<(usize, &Paragraph)> {
        let (start, end) = self.ordered();
        let first = self.paragraph_index(&start.paragraph_id).unwrap_or(0);
        let last = self.paragraph_index(&end.paragraph_id).unwrap_or(first);
        let story = self.story(&start.paragraph_id);
        let paragraphs = self.doc.paragraphs.iter().enumerate().take(last + 1).skip(first);
        paragraphs.filter(|(i, p)| *i == first || *i == last || self.story(&p.id).flows_into(story)).collect()
    }

    /// The text as shown without cloning runs.
    pub fn shown_text_str<'a>(&self, paragraph: &'a Paragraph) -> &'a str {
        if self.original_view && paragraph.original_runs.is_some() {
            paragraph.original_text.as_deref().unwrap_or(&paragraph.text)
        } else {
            &paragraph.text
        }
    }

    /// The runs as shown without cloning.
    pub fn shown_runs<'a>(&self, paragraph: &'a Paragraph) -> &'a [Run] {
        if self.original_view
            && let Some(runs) = &paragraph.original_runs
        {
            return runs;
        }
        &paragraph.runs
    }

    /// The text and runs as shown: the original text in the Original view.
    pub fn shown(&self, paragraph: &Paragraph) -> (String, Vec<Run>) {
        (self.shown_text_str(paragraph).to_string(), self.shown_runs(paragraph).to_vec())
    }

    fn shown_text(&self, id: &str) -> String {
        self.paragraph(id).map(|p| self.shown_text_str(p).to_string()).unwrap_or_default()
    }

    pub fn is_collapsed(&self) -> bool {
        self.anchor == self.focus
    }

    pub fn is_cross(&self) -> bool {
        self.anchor.paragraph_id != self.focus.paragraph_id
    }

    fn order_positions(&self, a_pos: &TextPosition, b_pos: &TextPosition) -> (TextPosition, TextPosition) {
        let a = self.paragraph_index(&a_pos.paragraph_id).unwrap_or(0);
        let b = self.paragraph_index(&b_pos.paragraph_id).unwrap_or(0);
        if a < b || (a == b && a_pos.offset <= b_pos.offset) {
            (a_pos.clone(), b_pos.clone())
        } else {
            (b_pos.clone(), a_pos.clone())
        }
    }

    /// The selection in document order.
    pub fn ordered(&self) -> (TextPosition, TextPosition) {
        self.order_positions(&self.anchor, &self.focus)
    }

    /// The selected byte range inside one paragraph, if the selection touches it.
    pub fn selection_in(&self, paragraph_id: &str) -> Option<(usize, usize)> {
        if self.is_collapsed() {
            return None;
        }
        let (start, end) = self.ordered();
        let index = self.paragraph_index(paragraph_id)?;
        let first = self.paragraph_index(&start.paragraph_id)?;
        let last = self.paragraph_index(&end.paragraph_id)?;
        if index < first || index > last {
            return None;
        }
        if index != first && index != last && !self.story(paragraph_id).flows_into(self.story(&start.paragraph_id)) {
            return None;
        }
        let len = self.shown_text(paragraph_id).len();
        let a = if index == first { start.offset.min(len) } else { 0 };
        let b = if index == last { end.offset.min(len) } else { len };
        Some((a, b))
    }

    fn clamp(&self, position: &TextPosition) -> TextPosition {
        match self.paragraph(&position.paragraph_id) {
            Some(p) => {
                let text = self.shown_text_str(p);
                TextPosition { paragraph_id: p.id.clone(), offset: snap_back(text, position.offset) }
            }
            None => TextPosition { paragraph_id: self.doc.paragraphs.first().map(|p| p.id.clone()).unwrap_or_default(), offset: 0 },
        }
    }

    /// Put the caret (and the anchor too, unless extending).
    pub fn set_caret(&mut self, position: TextPosition, extend: bool) {
        self.close_undo_group();
        let position = self.clamp(&position);
        if !extend {
            self.anchor = position.clone();
        }
        self.focus = position;
    }

    pub fn select(&mut self, anchor: TextPosition, focus: TextPosition) {
        let anchor = self.clamp(&anchor);
        let focus = self.clamp(&focus);
        // Keep the open undo group when UIKit / iPad `collapse_keyboard_selection`
        // selects the single grapheme about to be deleted or collapses back to the
        // group's expected caret right before sending Delete/Backspace.
        let keep_open = match &self.open_group {
            OpenGroup::Closed => false,
            OpenGroup::Typing { expected_caret, .. } => anchor == focus && anchor == *expected_caret,
            OpenGroup::Deleting { direction, expected_caret, .. } => {
                if anchor == focus {
                    anchor == *expected_caret
                } else {
                    let (start, end) = self.order_positions(&anchor, &focus);
                    match direction {
                        DeleteDirection::Backward => end == *expected_caret && start == self.step(expected_caret, false),
                        DeleteDirection::Forward => start == *expected_caret && end == self.step(expected_caret, true),
                    }
                }
            }
        };
        if !keep_open {
            self.close_undo_group();
        }
        self.anchor = anchor;
        self.focus = focus;
    }

    pub fn select_all(&mut self) {
        self.close_undo_group();
        let story = self.story(&self.focus.paragraph_id);
        let (Some(first), Some(last)) = (self.edge_of(story, false), self.edge_of(story, true)) else { return };
        let anchor = TextPosition { paragraph_id: first.id.clone(), offset: 0 };
        let focus = TextPosition { paragraph_id: last.id.clone(), offset: self.shown_text_str(last).len() };
        (self.anchor, self.focus) = (anchor, focus);
    }

    /// The first or last paragraph of a story.
    fn edge_of(&self, story: Story, last: bool) -> Option<&Paragraph> {
        let within = |p: &&Paragraph| self.story(&p.id) == story;
        if last { self.doc.paragraphs.iter().rev().find(within) } else { self.doc.paragraphs.iter().find(within) }
    }

    /// Left or Right by one grapheme, crossing paragraph ends. Without Shift a
    /// selection collapses to its edge first, as text fields do.
    pub fn move_horizontal(&mut self, forward: bool, extend: bool) {
        if !extend && !self.is_collapsed() {
            let (start, end) = self.ordered();
            let edge = if forward { end } else { start };
            self.set_caret(edge, false);
            return;
        }
        let target = self.step(&self.focus, forward);
        self.set_caret(target, extend);
    }

    fn step(&self, from: &TextPosition, forward: bool) -> TextPosition {
        let text = self.shown_text(&from.paragraph_id);
        if forward {
            if from.offset < text.len() {
                return TextPosition { paragraph_id: from.paragraph_id.clone(), offset: next_boundary(&text, from.offset) };
            }
            if let Some(next) = self.neighbor(&from.paragraph_id, true) {
                return TextPosition { paragraph_id: next.id.clone(), offset: 0 };
            }
        } else {
            if from.offset > 0 {
                return TextPosition { paragraph_id: from.paragraph_id.clone(), offset: prev_boundary(&text, from.offset) };
            }
            if let Some(prev) = self.neighbor(&from.paragraph_id, false) {
                return TextPosition { paragraph_id: prev.id.clone(), offset: self.shown_text_str(prev).len() };
            }
        }
        from.clone()
    }

    /// Option-Left and Option-Right.
    pub fn move_word(&mut self, forward: bool, extend: bool) {
        let text = self.shown_text(&self.focus.paragraph_id);
        let offset = self.focus.offset;
        let at_edge = if forward { offset >= text.len() } else { offset == 0 };
        if at_edge {
            let target = self.step(&self.focus, forward);
            self.set_caret(target, extend);
            return;
        }
        let next = if forward { crate::text::next_word(&text, offset) } else { crate::text::prev_word(&text, offset) };
        self.set_caret(TextPosition { paragraph_id: self.focus.paragraph_id.clone(), offset: next }, extend);
    }

    /// Cmd-Up and Cmd-Down.
    pub fn move_to_document_edge(&mut self, end: bool, extend: bool) {
        let Some(paragraph) = self.edge_of(self.story(&self.focus.paragraph_id), end) else { return };
        let offset = if end { self.shown_text_str(paragraph).len() } else { 0 };
        let target = TextPosition { paragraph_id: paragraph.id.clone(), offset };
        self.set_caret(target, extend);
    }

    // ----- history ----------------------------------------------------------

    fn close_undo_group(&mut self) {
        self.open_group = OpenGroup::Closed;
    }

    fn recompute_history_bytes(&mut self) {
        if self.snapshot_op_count == 0 {
            self.history_bytes = self.delta_history_bytes;
            return;
        }
        let mut seen: HashSet<usize> = HashSet::new();
        let mut snap_bytes = 0usize;
        for step in self.undo.iter().chain(self.redo.iter()) {
            for op in &step.ops {
                if let HistoryOp::Snapshot(doc) = op {
                    snap_bytes += std::mem::size_of::<HistoryOp>() + office_doc_approx_bytes_dedup(doc, &mut seen);
                }
            }
        }
        self.history_bytes = self.delta_history_bytes + snap_bytes;
    }

    fn clear_redo(&mut self) {
        let mut snaps_removed = 0usize;
        while let Some(step) = self.redo.pop_back() {
            self.delta_history_bytes = self.delta_history_bytes.saturating_sub(step.delta_bytes);
            snaps_removed += step.snapshot_count;
        }
        if snaps_removed > 0 {
            self.snapshot_op_count = self.snapshot_op_count.saturating_sub(snaps_removed);
            self.recompute_history_bytes();
        } else if self.snapshot_op_count == 0 {
            self.history_bytes = self.delta_history_bytes;
        } else {
            self.recompute_history_bytes();
        }
    }

    fn enforce_history_limits(&mut self) {
        let mut snaps_removed = 0usize;
        while self.undo.len() > UNDO_LIMIT {
            if let Some(evicted) = self.undo.pop_front() {
                self.delta_history_bytes = self.delta_history_bytes.saturating_sub(evicted.delta_bytes);
                snaps_removed += evicted.snapshot_count;
            }
        }
        if snaps_removed > 0 {
            self.snapshot_op_count = self.snapshot_op_count.saturating_sub(snaps_removed);
            self.recompute_history_bytes();
        } else if self.snapshot_op_count == 0 {
            self.history_bytes = self.delta_history_bytes;
        }
        while self.history_bytes > self.history_memory_limit && self.undo.len() > 1 {
            if let Some(evicted) = self.undo.pop_front() {
                self.delta_history_bytes = self.delta_history_bytes.saturating_sub(evicted.delta_bytes);
                if evicted.snapshot_count > 0 {
                    self.snapshot_op_count = self.snapshot_op_count.saturating_sub(evicted.snapshot_count);
                    self.recompute_history_bytes();
                } else {
                    self.history_bytes = self.history_bytes.saturating_sub(evicted.delta_bytes);
                }
            }
        }
    }

    fn should_join_group(&self, intent: EditIntent, pre_anchor: &TextPosition, pre_focus: &TextPosition) -> bool {
        if self.undo.is_empty() {
            return false;
        }
        match (&self.open_group, intent) {
            (
                OpenGroup::Typing { last_was_separator, expected_caret },
                EditIntent::Typing { was_collapsed: true, first_is_word, .. },
            ) => pre_anchor == expected_caret && pre_focus == expected_caret && !(*last_was_separator && first_is_word),
            (
                OpenGroup::Deleting { direction: prev_dir, last_was_separator, expected_caret },
                EditIntent::Deleting { direction, deleted_is_word },
            ) => {
                pre_anchor == expected_caret
                    && pre_focus == expected_caret
                    && *prev_dir == direction
                    && !(*last_was_separator && deleted_is_word)
            }
            _ => false,
        }
    }

    fn push_history_op(
        &mut self,
        op: HistoryOp,
        forward_text_edits: Option<&[TextEdit]>,
        after: Option<TextRange>,
        intent: EditIntent,
    ) {
        let pre_anchor = self.anchor.clone();
        let pre_focus = self.focus.clone();
        let pre_generation = self.generation;

        self.clear_redo();
        self.generation = self.next_generation;
        self.next_generation += 1;
        if let Some(range) = after {
            self.anchor = range.anchor;
            self.focus = range.focus;
        }
        self.anchor = self.clamp(&self.anchor);
        self.focus = self.clamp(&self.focus);

        if self.should_join_group(intent, &pre_anchor, &pre_focus) {
            let mut need_recompute = false;
            if let Some(step) = self.undo.back_mut() {
                let (delta, snap_delta) = step.push_op(op, forward_text_edits);
                self.delta_history_bytes = (self.delta_history_bytes as isize + delta).max(0) as usize;
                self.snapshot_op_count = (self.snapshot_op_count as isize + snap_delta).max(0) as usize;
                if snap_delta != 0 {
                    need_recompute = true;
                } else {
                    self.history_bytes = (self.history_bytes as isize + delta).max(0) as usize;
                }
                step.after_anchor = self.anchor.clone();
                step.after_focus = self.focus.clone();
                step.after_generation = self.generation;
            }
            if need_recompute {
                self.recompute_history_bytes();
            }
        } else {
            let step = HistoryStep::new(
                op,
                pre_anchor,
                pre_focus,
                self.anchor.clone(),
                self.focus.clone(),
                pre_generation,
                self.generation,
            );
            let step_delta_bytes = step.delta_bytes;
            let step_snaps = step.snapshot_count;
            self.delta_history_bytes += step_delta_bytes;
            self.snapshot_op_count += step_snaps;
            self.undo.push_back(step);
            if step_snaps > 0 {
                self.recompute_history_bytes();
            } else {
                self.history_bytes += step_delta_bytes;
            }
        }

        self.enforce_history_limits();
        self.open_group = match intent {
            EditIntent::Typing { last_was_separator, .. } if self.is_collapsed() => {
                OpenGroup::Typing { last_was_separator, expected_caret: self.focus.clone() }
            }
            EditIntent::Deleting { direction, deleted_is_word } if self.is_collapsed() => OpenGroup::Deleting {
                direction,
                last_was_separator: !deleted_is_word,
                expected_caret: self.focus.clone(),
            },
            _ => OpenGroup::Closed,
        };
        self.error = None;
    }

    fn perform(&mut self, next: OfficeDocument, after: Option<TextRange>, intent: EditIntent) {
        let prior = std::mem::replace(&mut self.doc, next);
        self.structure_generation = fresh_structure_generation();
        self.edit_log.clear();
        self.stats.set(None);
        self.index.borrow_mut().key = None;
        self.push_history_op(HistoryOp::Snapshot(Box::new(prior)), None, after, intent);
    }

    fn record_text_patch(&mut self, changed_ids: Vec<String>, word_delta: isize, utf16_delta: isize) {
        self.text_seq += 1;
        if self.edit_log.len() >= EDIT_LOG_LIMIT {
            self.edit_log.pop_front();
        }
        self.edit_log.push_back((self.text_seq, IncrementalEdit::Text(changed_ids)));
        if let Some((words, utf16)) = self.stats.get() {
            self.stats.set(Some(((words as isize + word_delta) as usize, (utf16 as isize + utf16_delta) as usize)));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_range_patch(
        &mut self,
        first: usize,
        old_count: usize,
        new_count: usize,
        body_block_first: Option<usize>,
        table_id: Option<String>,
        removed_ids: Vec<String>,
        inserted_ids: Vec<String>,
        changed_neighbors: Vec<usize>,
        word_delta: isize,
        utf16_delta: isize,
    ) {
        self.splice_seq += 1;
        self.text_seq += 1;

        {
            let mut index = self.index.borrow_mut();
            if index.key == Some((self.structure_generation, self.splice_seq - 1)) {
                for id in &removed_ids {
                    index.map.remove(id);
                }
                let delta = new_count as isize - old_count as isize;
                if delta != 0 {
                    let shift_from = first + old_count;
                    for v in index.map.values_mut() {
                        if *v >= shift_from {
                            *v = (*v as isize + delta) as usize;
                        }
                    }
                }
                for (offset, id) in inserted_ids.iter().enumerate() {
                    index.map.insert(id.clone(), first + offset);
                }
                if index.map.len() == self.doc.paragraphs.len() {
                    index.key = Some((self.structure_generation, self.splice_seq));
                } else {
                    index.key = None;
                }
            } else {
                index.key = None;
            }
        }

        let changed_neighbor_ids: Vec<String> = changed_neighbors
            .into_iter()
            .filter_map(|idx| self.doc.paragraphs.get(idx).map(|p| p.id.clone()))
            .collect();

        if self.edit_log.len() >= EDIT_LOG_LIMIT {
            self.edit_log.pop_front();
        }
        self.edit_log.push_back((
            self.text_seq,
            IncrementalEdit::ParagraphSplice {
                first,
                old_count,
                new_count,
                body_block_first,
                table_id,
                removed_ids,
                inserted_ids,
                changed_neighbor_ids,
            },
        ));
        if let Some((words, utf16)) = self.stats.get() {
            self.stats.set(Some(((words as isize + word_delta) as usize, (utf16 as isize + utf16_delta) as usize)));
        }
    }

    fn apply_text_edits(&mut self, edits: &[TextEdit], after: Option<TextRange>, intent: EditIntent) -> Result<(), String> {
        let use_in_place = matches!(&self.doc, OfficeDocument::Docx(d) if !d.edits_touch_literal_breaks(edits));
        if use_in_place {
            let OfficeDocument::Docx(docx) = &mut self.doc else { unreachable!() };
            if let Some(patch) = docx.replace_text_in_place(edits).map_err(message)? {
                let changed_ids: Vec<String> = patch
                    .changed_paragraphs
                    .iter()
                    .filter_map(|&idx| self.doc.paragraphs.get(idx).map(|p| p.id.clone()))
                    .collect();
                self.record_text_patch(changed_ids, patch.word_delta, patch.utf16_delta);
                self.push_history_op(
                    HistoryOp::TextDelta {
                        inverse: patch.inverse,
                        newly_invalidated: patch.newly_invalidated,
                        revision: patch.previous_revision,
                    },
                    Some(edits),
                    after,
                    intent,
                );
            } else {
                if let Some(range) = after {
                    self.anchor = range.anchor;
                    self.focus = range.focus;
                }
                self.anchor = self.clamp(&self.anchor);
                self.focus = self.clamp(&self.focus);
                self.error = None;
            }
            return Ok(());
        }
        let next = replace_rich_text(&self.doc, edits).map_err(message)?;
        self.perform(next, after, intent);
        Ok(())
    }

    fn reject(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        let reason = reason.trim_end();
        self.error = Some(if reason.ends_with('.') { format!("{reason} The change was not applied.") } else { format!("{reason}. The change was not applied.") });
    }

    fn apply_history_op(&mut self, op: HistoryOp) -> Result<HistoryOp, (Option<HistoryOp>, String)> {
        match op {
            HistoryOp::Snapshot(doc) => {
                let prior = std::mem::replace(&mut self.doc, *doc);
                self.structure_generation = fresh_structure_generation();
                self.edit_log.clear();
                self.stats.set(None);
                self.index.borrow_mut().key = None;
                Ok(HistoryOp::Snapshot(Box::new(prior)))
            }
            HistoryOp::TextDelta { inverse, newly_invalidated, revision } => {
                let OfficeDocument::Docx(docx) = &mut self.doc else {
                    return Err((
                        Some(HistoryOp::TextDelta { inverse, newly_invalidated, revision }),
                        "Document format mismatch.".into(),
                    ));
                };
                match docx.restore_text_patch_in_place(&inverse, &newly_invalidated, revision) {
                    Ok(Some(patch)) => {
                        let changed_ids: Vec<String> = patch
                            .changed_paragraphs
                            .iter()
                            .filter_map(|&idx| self.doc.paragraphs.get(idx).map(|p| p.id.clone()))
                            .collect();
                        self.record_text_patch(changed_ids, patch.word_delta, patch.utf16_delta);
                        Ok(HistoryOp::TextDelta {
                            inverse: patch.inverse,
                            newly_invalidated: patch.newly_invalidated,
                            revision: patch.previous_revision,
                        })
                    }
                    Ok(None) => Ok(HistoryOp::TextDelta { inverse, newly_invalidated, revision: self.doc.revision }),
                    Err(error) => Err((Some(HistoryOp::TextDelta { inverse, newly_invalidated, revision }), message(error))),
                }
            }
            HistoryOp::RangeDelta(delta) => {
                let OfficeDocument::Docx(docx) = &mut self.doc else {
                    return Err((Some(HistoryOp::RangeDelta(delta)), "Document format mismatch.".into()));
                };
                match docx.restore_range_in_place(*delta) {
                    Ok(DocxRangePatch {
                        inverse,
                        first,
                        old_count,
                        new_count,
                        body_block_first,
                        table_id,
                        removed_ids,
                        inserted_ids,
                        changed_neighbors,
                        word_delta,
                        utf16_delta,
                        ..
                    }) => {
                        if old_count > 0 || new_count > 0 {
                            self.record_range_patch(
                                first,
                                old_count,
                                new_count,
                                body_block_first,
                                table_id,
                                removed_ids,
                                inserted_ids,
                                changed_neighbors,
                                word_delta,
                                utf16_delta,
                            );
                        }
                        Ok(HistoryOp::RangeDelta(Box::new(inverse)))
                    }
                    Err(boxed) => {
                        let (returned_delta, error) = *boxed;
                        Err((Some(HistoryOp::RangeDelta(Box::new(returned_delta))), message(error)))
                    }
                }
            }
        }
    }

    fn restore(&mut self, from_undo: bool) {
        if !self.can_mutate() {
            return;
        }
        self.close_undo_group();
        let Some(mut step) = (if from_undo { self.undo.pop_back() } else { self.redo.pop_back() }) else { return };
        self.delta_history_bytes = self.delta_history_bytes.saturating_sub(step.delta_bytes);
        self.snapshot_op_count = self.snapshot_op_count.saturating_sub(step.snapshot_count);
        let step_had_snapshot = step.snapshot_count > 0;
        if !step_had_snapshot {
            self.history_bytes = self.history_bytes.saturating_sub(step.delta_bytes);
        }

        let mut reversed_ops: Vec<HistoryOp> = Vec::with_capacity(step.ops.len());
        let mut failed: Option<(Option<HistoryOp>, String)> = None;
        while let Some(op) = step.ops.pop() {
            match self.apply_history_op(op) {
                Ok(inv) => reversed_ops.push(inv),
                Err((kept, reason)) => {
                    failed = Some((kept, reason));
                    break;
                }
            }
        }

        if let Some((kept, reason)) = failed {
            if let Some(op) = kept {
                step.ops.push(op);
            }
            while let Some(inv) = reversed_ops.pop() {
                if let Ok(restored) = self.apply_history_op(inv) {
                    step.ops.push(restored);
                }
            }
            step.recompute_metrics();
            self.delta_history_bytes += step.delta_bytes;
            self.snapshot_op_count += step.snapshot_count;
            let put_back_snaps = step.snapshot_count;
            let put_back_delta = step.delta_bytes;
            if from_undo {
                self.undo.push_back(step);
            } else {
                self.redo.push_back(step);
            }
            if step_had_snapshot || put_back_snaps > 0 {
                self.recompute_history_bytes();
            } else {
                self.history_bytes += put_back_delta;
            }
            self.error = Some(format!("{} could not be applied: {reason}", if from_undo { "Undo" } else { "Redo" }));
            return;
        }

        let mut opposite = HistoryStep {
            ops: reversed_ops,
            before_anchor: step.before_anchor.clone(),
            before_focus: step.before_focus.clone(),
            after_anchor: step.after_anchor.clone(),
            after_focus: step.after_focus.clone(),
            before_generation: step.before_generation,
            after_generation: step.after_generation,
            delta_bytes: 0,
            snapshot_count: 0,
        };
        opposite.recompute_metrics();
        let opp_delta = opposite.delta_bytes;
        let opp_snaps = opposite.snapshot_count;
        self.delta_history_bytes += opp_delta;
        self.snapshot_op_count += opp_snaps;
        if from_undo {
            self.redo.push_back(opposite);
            self.generation = step.before_generation;
            self.anchor = self.clamp(&step.before_anchor);
            self.focus = self.clamp(&step.before_focus);
        } else {
            self.undo.push_back(opposite);
            self.generation = step.after_generation;
            self.anchor = self.clamp(&step.after_anchor);
            self.focus = self.clamp(&step.after_focus);
        }
        if step_had_snapshot || opp_snaps > 0 {
            self.recompute_history_bytes();
        } else {
            self.history_bytes += opp_delta;
        }
        self.error = None;
    }

    pub fn undo(&mut self) {
        self.restore(true);
    }

    pub fn redo(&mut self) {
        self.restore(false);
    }

    /// Run engine operations as one standalone undo step.
    pub fn apply(&mut self, operations: Vec<Operation>) -> bool {
        self.apply_then(operations, None)
    }

    fn apply_then(&mut self, operations: Vec<Operation>, after: Option<TextRange>) -> bool {
        if !self.can_mutate() || operations.is_empty() {
            return false;
        }
        if operations.len() == 1
            && matches!(
                operations[0],
                Operation::FormatRun { .. } | Operation::FormatRange { .. } | Operation::FormatParagraph { .. }
            )
            && let OfficeDocument::Docx(docx) = &mut self.doc
        {
            match docx.apply_format_in_place(&operations[0]) {
                Ok(InPlaceRangeOutcome::Applied(patch)) => {
                    let DocxRangePatch {
                        inverse,
                        selection,
                        first,
                        old_count,
                        new_count,
                        body_block_first,
                        table_id,
                        removed_ids,
                        inserted_ids,
                        changed_neighbors,
                        word_delta,
                        utf16_delta,
                    } = *patch;
                    if old_count > 0 || new_count > 0 {
                        self.record_range_patch(
                            first,
                            old_count,
                            new_count,
                            body_block_first,
                            table_id,
                            removed_ids,
                            inserted_ids,
                            changed_neighbors,
                            word_delta,
                            utf16_delta,
                        );
                    }
                    self.push_history_op(
                        HistoryOp::RangeDelta(Box::new(inverse)),
                        None,
                        after.or(Some(selection)),
                        EditIntent::Standalone,
                    );
                    return true;
                }
                Ok(InPlaceRangeOutcome::NoOp(_)) => {
                    if let Some(range) = after {
                        self.select(range.anchor, range.focus);
                    }
                    self.error = None;
                    return true;
                }
                Ok(InPlaceRangeOutcome::Fallback) => {}
                Err(error) => {
                    self.reject(error.message);
                    return false;
                }
            }
        }
        match apply_rich_operations(&self.doc, &operations) {
            Ok(next) => {
                self.perform(next, after, EditIntent::Standalone);
                true
            }
            Err(error) => {
                self.reject(error.message);
                false
            }
        }
    }

    // ----- typing ---------------------------------------------------------

    /// Find case-sensitive, non-overlapping matches in paragraph order.
    pub fn find_text(&self, query: &str) -> Vec<TextRange> {
        if query.is_empty() {
            return Vec::new();
        }
        self.doc.paragraphs.iter().flat_map(|paragraph| {
            paragraph.text.match_indices(query).map(move |(offset, _)| TextRange {
                anchor: TextPosition { paragraph_id: paragraph.id.clone(), offset },
                focus: TextPosition { paragraph_id: paragraph.id.clone(), offset: offset + query.len() },
            })
        }).collect()
    }

    pub fn can_replace_found_text(&self) -> bool {
        self.can_mutate() && !self.tracking && self.doc.revisions.is_empty()
    }

    /// Replace found text in one undo step without flattening unrelated runs:
    /// the match at `index`, or every one. Returns how many were replaced and
    /// how many were left because they touch a part that cannot be edited.
    pub fn replace_found_text(&mut self, query: &str, replacement: &str, index: Option<usize>) -> Result<(usize, usize), String> {
        if !self.can_replace_found_text() {
            return Err("This document is read-only.".into());
        }
        if replacement.contains(['\t', '\r', '\n']) {
            return Err("Find and replace cannot insert tabs or paragraph breaks.".into());
        }
        let mut edits = Vec::new();
        let mut ordinal = 0;
        let (mut count, mut left) = (0, 0);
        for paragraph in &self.doc.paragraphs {
            if query.is_empty() {
                break;
            }
            let mut ranges: Vec<_> = paragraph.text.match_indices(query).filter_map(|(start, _)| {
                let replace = index.is_none_or(|i| i == ordinal);
                ordinal += 1;
                replace.then_some(start..start + query.len())
            }).collect();
            if ranges.is_empty() {
                continue;
            }
            let found = ranges.len();
            let mut start = 0;
            for run in &paragraph.runs {
                let end = start + run.text.len();
                if !run.can_edit {
                    ranges.retain(|range| end <= range.start || start >= range.end);
                }
                start = end;
            }
            count += ranges.len();
            left += found - ranges.len();
            let mut start = 0;
            for run in &paragraph.runs {
                let end = start + run.text.len();
                let mut text = run.text.clone();
                for range in ranges.iter().rev() {
                    if end <= range.start || start >= range.end {
                        continue;
                    }
                    let insert = if range.start >= start { replacement } else { "" };
                    text.replace_range(range.start.saturating_sub(start)..(range.end - start).min(run.text.len()), insert);
                }
                if text != run.text {
                    edits.push(TextEdit { run_id: run.id.clone(), text });
                }
                start = end;
            }
        }
        if count == 0 && left > 0 {
            return Err(LOCKED.into());
        }
        if !edits.is_empty() {
            self.apply_text_edits(&edits, None, EditIntent::Standalone)?;
        }
        Ok((count, left))
    }

    /// Replace the selection with `text` (typing).
    pub fn replace_selection(&mut self, text: &str) -> bool {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let intent = typing_intent(&normalized, self.is_collapsed());
        self.replace_selection_with_intent(&normalized, intent)
    }

    fn replace_selection_with_intent(&mut self, text: &str, intent: EditIntent) -> bool {
        let (start, end) = self.ordered();
        self.replace_range_with_intent(start, end, text, intent)
    }

    /// Commit an IME composition over `start..end` as one standalone undo step.
    pub fn commit_composition(&mut self, start: TextPosition, end: TextPosition, text: &str) -> bool {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        self.replace_range_with_intent(start, end, &normalized, EditIntent::Standalone)
    }

    pub fn replace_range(&mut self, start: TextPosition, end: TextPosition, text: &str) -> bool {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let at_caret = start == end && self.is_collapsed() && start == self.focus;
        let intent = typing_intent(&normalized, at_caret);
        self.replace_range_with_intent(start, end, &normalized, intent)
    }

    fn replace_range_with_intent(&mut self, start: TextPosition, end: TextPosition, text: &str, intent: EditIntent) -> bool {
        if !self.can_mutate() {
            return false;
        }
        if [&start, &end].iter().any(|p| self.paragraph(&p.paragraph_id).is_some_and(|p| p.locked)) {
            self.reject(LOCKED);
            return false;
        }
        if start.paragraph_id == end.paragraph_id && !text.contains('\n') {
            return self.replace_in_paragraph(&start.paragraph_id, start.offset, end.offset, text, intent);
        }
        if self.tracking {
            self.reject("Turn off paragraph text tracking before structural or cross-paragraph editing.");
            return false;
        }
        if self.is_docx() {
            return self.replace_structural(start, end, text, intent);
        }
        if start.paragraph_id != end.paragraph_id {
            self.reject("Editing across paragraphs is supported for Word documents only.");
            return false;
        }
        self.paste_paragraphs(&start.paragraph_id, start.offset, end.offset, text)
    }

    fn replace_in_paragraph(&mut self, paragraph_id: &str, start: usize, end: usize, text: &str, intent: EditIntent) -> bool {
        let caret = |offset: usize| {
            let p = TextPosition { paragraph_id: paragraph_id.to_string(), offset };
            TextRange { anchor: p.clone(), focus: p }
        };
        if self.tracking {
            let Some(paragraph) = self.paragraph(paragraph_id).cloned() else { return false };
            let images = self.doc.images.iter().any(|i| i.paragraph_id == paragraph_id);
            if paragraph.runs.len() != 1
                || paragraph.original_runs.as_ref().is_some_and(|r| r.len() > 1)
                || paragraph.runs.iter().any(|r| r.hyperlink_id.is_some() || !r.page_breaks.is_empty())
                || images
            {
                self.reject("Text tracking cannot safely replace mixed formatting or inline-owned content.");
                return false;
            }
            if start > end || end > paragraph.text.len() || text.contains('\t') {
                self.reject("This input cannot safely edit the selected text.");
                return false;
            }
            let next = splice(&paragraph.text, start, end, text);
            if next == paragraph.text {
                self.select(caret(start + text.len()).anchor, caret(start + text.len()).focus);
                return true;
            }
            let author = self.review_author.trim().to_string();
            if author.is_empty() {
                self.reject("Enter a revision author before tracking text.");
                return false;
            }
            return self.apply_then(vec![Operation::TrackParagraphText { paragraph_id: paragraph_id.into(), text: next, author }], Some(caret(start + text.len())));
        }
        let input = {
            let Some(paragraph) = self.paragraph(paragraph_id) else { return false };
            if !paragraph.revision_ids.is_empty() {
                None
            } else {
                Some(paragraph_input(paragraph, start, end, text))
            }
        };
        let Some(input) = input else {
            self.reject("This paragraph has tracked changes. Accept or reject them, or turn on paragraph text tracking, before editing it.");
            return false;
        };
        match input {
            Ok((edits, after)) if edits.is_empty() => {
                let range = caret(after);
                self.select(range.anchor, range.focus);
                true
            }
            Ok((edits, after)) => match self.apply_text_edits(&edits, Some(caret(after)), intent) {
                Ok(()) => true,
                Err(reason) => {
                    self.reject(reason);
                    false
                }
            },
            // A Word paragraph with no runs, or a run the adapter refuses,
            // still has the engine's source-preserving range edit.
            Err(_) if self.is_docx() && !text.contains('\t') => self.replace_structural(
                TextPosition { paragraph_id: paragraph_id.into(), offset: start },
                TextPosition { paragraph_id: paragraph_id.into(), offset: end },
                text,
                intent,
            ),
            Err(reason) => {
                self.reject(reason);
                false
            }
        }
    }

    fn replace_structural(&mut self, start: TextPosition, end: TextPosition, text: &str, intent: EditIntent) -> bool {
        let range = TextRange { anchor: start, focus: end };
        if let OfficeDocument::Docx(docx) = &mut self.doc {
            match docx.replace_range_in_place(&range, text) {
                Ok(InPlaceRangeOutcome::NoOp(selection)) => {
                    self.select(selection.anchor, selection.focus);
                    self.error = None;
                    return true;
                }
                Ok(InPlaceRangeOutcome::Applied(patch)) => {
                    let DocxRangePatch {
                        inverse,
                        selection,
                        first,
                        old_count,
                        new_count,
                        body_block_first,
                        table_id,
                        removed_ids,
                        inserted_ids,
                        changed_neighbors,
                        word_delta,
                        utf16_delta,
                    } = *patch;
                    self.record_range_patch(
                        first,
                        old_count,
                        new_count,
                        body_block_first,
                        table_id,
                        removed_ids,
                        inserted_ids,
                        changed_neighbors,
                        word_delta,
                        utf16_delta,
                    );
                    self.push_history_op(HistoryOp::RangeDelta(Box::new(inverse)), None, Some(selection), intent);
                    return true;
                }
                Ok(InPlaceRangeOutcome::Fallback) => {}
                Err(error) => {
                    self.reject(error.message);
                    return false;
                }
            }
        }
        match replace_rich_range(&self.doc, &range, text) {
            Ok((next, selection)) => {
                if next.revision == self.doc.revision {
                    self.select(selection.anchor, selection.focus);
                    self.error = None;
                } else {
                    self.perform(next, Some(selection), intent);
                }
                true
            }
            Err(error) => {
                self.reject(error.message);
                false
            }
        }
    }

    /// RTF and ODT paragraph breaks and multi-line paste (`pasteParagraphs`).
    fn paste_paragraphs(&mut self, paragraph_id: &str, start: usize, end: usize, text: &str) -> bool {
        let doc = self.doc.clone();
        let Some(paragraph) = doc.paragraph(paragraph_id).cloned() else { return false };
        let plain = paragraph.runs.len() == 1
            && paragraph.runs.iter().all(|r| {
                r.can_edit && r.hyperlink_id.is_none() && r.page_breaks.is_empty() && r.resolved_style.as_ref().is_none_or(|s| *s == r.style)
            })
            && paragraph.revision_ids.is_empty()
            && paragraph.style_id.is_none()
            && paragraph.list_kind.is_none()
            && paragraph.alignment.as_deref().is_none_or(|a| a == "left")
            && paragraph.spacing_before_points.is_none_or(|v| v == 0.0)
            && paragraph.spacing_after_points.is_none_or(|v| v == 0.0)
            && paragraph.line_spacing_multiple.is_none_or(|v| v == 1.0)
            && !doc.images.iter().any(|i| i.paragraph_id == paragraph_id)
            && !doc.comments.iter().any(|c| c.paragraph_id == paragraph_id);
        if !plain {
            self.reject("Rich paragraph breaks and multiline paste need source-safe structural editing. The existing formatting and content were preserved.");
            return false;
        }
        if start > end || end > paragraph.text.len() || snap_back(&paragraph.text, start) != start || snap_back(&paragraph.text, end) != end {
            return false;
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let result = (|| -> markie_office::Result<(OfficeDocument, String)> {
            let mut next = apply_rich_operations(&doc, &[Operation::ReplaceParagraph { paragraph_id: paragraph_id.into(), text: format!("{}{}", &paragraph.text[..start], lines[0]) }])?;
            let mut after = paragraph_id.to_string();
            for (index, line) in lines.iter().enumerate().skip(1) {
                let before: HashSet<String> = next.paragraphs.iter().map(|p| p.id.clone()).collect();
                let tail = if index == lines.len() - 1 { &paragraph.text[end..] } else { "" };
                next = apply_rich_operations(&next, &[Operation::InsertParagraph { after_paragraph_id: InsertAt::After(after.clone()), text: format!("{line}{tail}") }])?;
                let inserted = next.paragraphs.iter().find(|p| !before.contains(&p.id)).map(|p| p.id.clone()).unwrap_or_default();
                after = inserted;
                let style = paragraph.runs[0].style.clone();
                if let Some(run) = next.paragraph(&after).and_then(|p| p.runs.first()).map(|r| r.id.clone()) {
                    let format = RunFormat {
                        bold: style.bold.map(Some),
                        italic: style.italic.map(Some),
                        underline: style.underline.clone().map(Some),
                        color: style.color.clone().map(Some),
                        font_family: style.font_family.clone().map(Some),
                        font_size_points: style.font_size_points.map(Some),
                    };
                    if format != RunFormat::default() {
                        next = apply_rich_operations(&next, &[Operation::FormatRun { run_id: run, style: format }])?;
                    }
                }
            }
            Ok((next, after))
        })();
        match result {
            Ok((next, after)) => {
                let caret = TextPosition { paragraph_id: after, offset: lines.last().map_or(0, |l| l.len()) };
                self.perform(next, Some(TextRange { anchor: caret.clone(), focus: caret }), EditIntent::Standalone);
                true
            }
            Err(error) => {
                self.reject(error.message);
                false
            }
        }
    }

    /// Backspace: the selection, else one grapheme back, else a join (Word).
    pub fn backspace(&mut self) -> bool {
        if !self.is_collapsed() {
            return self.replace_selection_with_intent("", EditIntent::Standalone);
        }
        let focus = self.focus.clone();
        if focus.offset == 0 {
            if !self.is_docx() || self.tracking {
                return false;
            }
            let Some(prev) = self.neighbor(&focus.paragraph_id, false) else { return false };
            let start = TextPosition { paragraph_id: prev.id.clone(), offset: prev.text.len() };
            return self.replace_range_with_intent(
                start,
                focus,
                "",
                EditIntent::Deleting { direction: DeleteDirection::Backward, deleted_is_word: false },
            );
        }
        let text = self.shown_text(&focus.paragraph_id);
        let prev = prev_boundary(&text, focus.offset);
        let deleted_is_word = is_word_grapheme(&text[prev..focus.offset]);
        let start = TextPosition { paragraph_id: focus.paragraph_id.clone(), offset: prev };
        self.replace_range_with_intent(
            start,
            focus,
            "",
            EditIntent::Deleting { direction: DeleteDirection::Backward, deleted_is_word },
        )
    }

    /// Forward Delete: the selection, else one grapheme on, else a join (Word).
    pub fn delete_forward(&mut self) -> bool {
        if !self.is_collapsed() {
            return self.replace_selection_with_intent("", EditIntent::Standalone);
        }
        let focus = self.focus.clone();
        let text = self.shown_text(&focus.paragraph_id);
        if focus.offset >= text.len() {
            if !self.is_docx() || self.tracking {
                return false;
            }
            // The endnotes after the body's last line are not its next paragraph.
            let story = self.story(&focus.paragraph_id);
            let Some(next) = self.neighbor(&focus.paragraph_id, true).filter(|p| self.story(&p.id) == story) else { return false };
            let end = TextPosition { paragraph_id: next.id.clone(), offset: 0 };
            return self.replace_range_with_intent(
                focus,
                end,
                "",
                EditIntent::Deleting { direction: DeleteDirection::Forward, deleted_is_word: false },
            );
        }
        let next = next_boundary(&text, focus.offset);
        let deleted_is_word = is_word_grapheme(&text[focus.offset..next]);
        let end = TextPosition { paragraph_id: focus.paragraph_id.clone(), offset: next };
        self.replace_range_with_intent(
            focus,
            end,
            "",
            EditIntent::Deleting { direction: DeleteDirection::Forward, deleted_is_word },
        )
    }

    /// Enter splits the paragraph at the caret as its own undo step.
    pub fn split(&mut self) -> bool {
        self.replace_selection_with_intent("\n", EditIntent::Standalone)
    }

    // ----- clipboard ------------------------------------------------------

    /// Copy is allowed in every view, read-only included.
    pub fn copy_text(&self) -> Option<String> {
        if self.is_collapsed() {
            return None;
        }
        let (start, end) = self.ordered();
        if self.original_view && start.paragraph_id == end.paragraph_id {
            let text = self.shown_text(&start.paragraph_id);
            return Some(text[start.offset.min(text.len())..end.offset.min(text.len())].to_string());
        }
        // Paragraphs joined with newlines (`wordRangeText`), without a text
        // box's that sit between them.
        let lines = self.selected_paragraphs().into_iter().map(|(_, p)| {
            let a = if p.id == start.paragraph_id { start.offset.min(p.text.len()) } else { 0 };
            let b = if p.id == end.paragraph_id { end.offset.min(p.text.len()) } else { p.text.len() };
            &p.text[a..b.max(a)]
        });
        Some(lines.collect::<Vec<_>>().join("\n"))
    }

    pub fn cut(&mut self) -> Option<String> {
        let text = self.copy_text()?;
        if self.replace_selection_with_intent("", EditIntent::Standalone) { Some(text) } else { None }
    }

    pub fn paste(&mut self, text: &str) -> bool {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if text.is_empty() {
            return false;
        }
        self.replace_selection_with_intent(&text, EditIntent::Standalone)
    }

    // ----- formatting -----------------------------------------------------

    /// The run the caret is in (`syncSelection`): the first run whose end is
    /// past the caret, else the last run that takes typing.
    pub fn caret_run(&self) -> Option<&Run> {
        let paragraph = self.paragraph(&self.focus.paragraph_id)?;
        let mut offset = 0;
        paragraph
            .runs
            .iter()
            .find(|run| {
                offset += run.text.len();
                offset > self.focus.offset
            })
            .or_else(|| paragraph.runs.iter().rev().find(|run| run.can_edit))
            .or(paragraph.runs.last())
    }

    /// The runs a format command would change.
    pub fn selected_runs(&self) -> Vec<&Run> {
        if self.is_collapsed() {
            return self.caret_run().into_iter().collect();
        }
        let (start, end) = self.ordered();
        let mut out = Vec::new();
        for (_, paragraph) in self.selected_paragraphs() {
            let a = if paragraph.id == start.paragraph_id { start.offset } else { 0 };
            let b = if paragraph.id == end.paragraph_id { end.offset } else { paragraph.text.len() };
            let mut offset = 0;
            for run in &paragraph.runs {
                let from = offset;
                offset += run.text.len();
                if offset > a && from < b {
                    out.push(run);
                }
            }
        }
        out
    }

    pub fn selection_format(&self) -> SelectionFormat {
        let styles: Vec<RunStyle> = self.selected_runs().into_iter().map(|r| r.resolved_style.clone().unwrap_or_else(|| r.style.clone())).collect();
        SelectionFormat {
            bold: Common::of(styles.iter().map(|s| s.bold == Some(true))),
            italic: Common::of(styles.iter().map(|s| s.italic == Some(true))),
            underline: Common::of(styles.iter().map(|s| s.underline.as_deref().is_some_and(|u| u != "none"))),
            font_family: Common::of(styles.iter().map(|s| s.font_family.clone())),
            font_size_points: Common::of(styles.iter().map(|s| s.font_size_points)),
            color: Common::of(styles.iter().map(|s| s.color.as_ref().map(|c| c.to_ascii_lowercase()))),
        }
    }

    fn body_paragraph_ids(&self) -> HashSet<&str> {
        self.doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Paragraph(id) => Some(id.as_str()),
                Block::Table(_) => None,
            })
            .collect()
    }

    /// Whether the selection can take run formatting (`editableSelection`).
    pub fn can_format_runs(&self) -> bool {
        let runs = self.selected_runs();
        // Word's engine formats the text around a note mark or a picture.
        let takes = if self.is_docx() { runs.iter().any(|r| r.can_edit) } else { !runs.is_empty() && runs.iter().all(|r| r.can_edit) };
        self.can_mutate() && self.capabilities().run_formatting && takes
    }

    /// Format the selected text, or the caret's run (`formatRun`).
    pub fn format_selection(&mut self, style: RunFormat) -> bool {
        if !self.can_format_runs() {
            return false;
        }
        let range = TextRange { anchor: self.anchor.clone(), focus: self.focus.clone() };
        if self.is_cross() {
            let (start, end) = self.ordered();
            let body = self.body_paragraph_ids();
            let selected = self.selected_paragraphs();
            if selected.iter().any(|(_, p)| !body.contains(p.id.as_str())) {
                self.reject("Cross-table formatting is not supported.");
                return false;
            }
            let operations = selected
                .into_iter()
                .filter_map(|(_, p)| {
                    let a = if p.id == start.paragraph_id { start.offset } else { 0 };
                    let b = if p.id == end.paragraph_id { end.offset } else { p.text.len() };
                    let mut offset = 0;
                    let takes = p.runs.iter().any(|run| {
                        let from = offset;
                        offset += run.text.len();
                        run.can_edit && from < b && offset > a
                    });
                    takes.then(|| Operation::FormatRange { paragraph_id: p.id.clone(), start: a, end: b, style: style.clone() })
                })
                .collect();
            return self.apply_then(operations, Some(range));
        }
        if !self.is_collapsed() {
            let (start, end) = self.ordered();
            return self.apply_then(vec![Operation::FormatRange { paragraph_id: start.paragraph_id, start: start.offset, end: end.offset, style }], Some(range));
        }
        let Some(run) = self.caret_run().filter(|r| r.can_edit).map(|r| r.id.clone()) else { return false };
        self.apply_then(vec![Operation::FormatRun { run_id: run, style }], Some(range))
    }

    pub fn toggle_bold(&mut self) -> bool {
        let on = self.selection_format().bold != Common::Value(true);
        self.format_selection(RunFormat { bold: Some(Some(on)), ..Default::default() })
    }

    pub fn toggle_italic(&mut self) -> bool {
        let on = self.selection_format().italic != Common::Value(true);
        self.format_selection(RunFormat { italic: Some(Some(on)), ..Default::default() })
    }

    pub fn toggle_underline(&mut self) -> bool {
        let value = if self.selection_format().underline == Common::Value(true) { "none" } else { "single" };
        self.format_selection(RunFormat { underline: Some(Some(value.into())), ..Default::default() })
    }

    pub fn clear_formatting(&mut self) -> bool {
        self.format_selection(RunFormat {
            bold: Some(None),
            italic: Some(None),
            underline: Some(None),
            color: Some(None),
            font_family: Some(None),
            font_size_points: Some(None),
        })
    }

    /// The paragraphs a paragraph command changes: every selected paragraph
    /// that is not locked.
    pub fn selected_paragraph_ids(&self) -> Vec<String> {
        self.selected_paragraphs().into_iter().filter(|(_, p)| !p.locked).map(|(_, p)| p.id.clone()).collect()
    }

    fn focus_paragraph(&self) -> Option<&Paragraph> {
        self.paragraph(&self.focus.paragraph_id)
    }

    /// Paragraph commands need a paragraph without pending revisions.
    pub fn can_format_paragraph(&self) -> bool {
        self.can_mutate() && self.focus_paragraph().is_some_and(|p| p.revision_ids.is_empty() && !p.locked)
    }

    fn paragraph_operations(&mut self, make: impl Fn(&str) -> Operation) -> bool {
        if !self.can_format_paragraph() {
            return false;
        }
        let range = TextRange { anchor: self.anchor.clone(), focus: self.focus.clone() };
        let operations = self
            .selected_paragraph_ids()
            .iter()
            .filter(|id| self.paragraph(id).is_some_and(|p| p.revision_ids.is_empty()))
            .map(|id| make(id))
            .collect();
        self.apply_then(operations, Some(range))
    }

    pub fn set_paragraph_style(&mut self, style_id: Option<&str>) -> bool {
        if !self.capabilities().named_styles {
            return false;
        }
        let style = style_id.map(str::to_string);
        self.paragraph_operations(|id| Operation::FormatParagraph {
            paragraph_id: id.into(),
            format: ParagraphFormat { style_id: Some(style.clone()), ..Default::default() },
        })
    }

    /// Toggles the list kind of the focus paragraph across the selection.
    pub fn toggle_list(&mut self, kind: ListKind) -> bool {
        if !self.capabilities().lists {
            return false;
        }
        let next = if self.focus_paragraph().and_then(|p| p.list_kind) == Some(kind) { None } else { Some(kind) };
        self.paragraph_operations(|id| Operation::SetList { paragraph_id: id.into(), kind: next })
    }

    /// `left`, `center`, `right` or `both` (justify).
    pub fn align(&mut self, alignment: &str) -> bool {
        if !self.capabilities().paragraph_formatting {
            return false;
        }
        let value = alignment.to_string();
        self.paragraph_operations(|id| Operation::FormatParagraph {
            paragraph_id: id.into(),
            format: ParagraphFormat { alignment: Some(Some(value.clone())), ..Default::default() },
        })
    }

    pub fn set_spacing(&mut self, format: ParagraphFormat) -> bool {
        if !self.capabilities().paragraph_formatting {
            return false;
        }
        self.paragraph_operations(|id| Operation::FormatParagraph { paragraph_id: id.into(), format: format.clone() })
    }

    pub fn set_page_layout(&mut self, layout: PageLayoutChange) -> bool {
        if !self.capabilities().page_layout {
            return false;
        }
        let range = TextRange { anchor: self.anchor.clone(), focus: self.focus.clone() };
        self.apply_then(vec![Operation::SetPageLayout { layout }], Some(range))
    }

    // ----- insert ---------------------------------------------------------

    fn apply_and_focus_new(&mut self, operations: Vec<Operation>) -> bool {
        let before: HashSet<String> = self.doc.paragraphs.iter().map(|p| p.id.clone()).collect();
        if !self.apply(operations) {
            return false;
        }
        if let Some(inserted) = self.doc.paragraphs.iter().find(|p| !before.contains(&p.id)).map(|p| p.id.clone()) {
            self.set_caret(TextPosition { paragraph_id: inserted, offset: 0 }, false);
            if let Some(step) = self.undo.back_mut() {
                step.after_anchor = self.anchor.clone();
                step.after_focus = self.focus.clone();
            }
        }
        true
    }

    /// Insert > Paragraph: an empty paragraph after the caret's paragraph.
    pub fn insert_paragraph(&mut self) -> bool {
        let after = match self.focus_paragraph() {
            Some(p) => InsertAt::After(p.id.clone()),
            None => InsertAt::End,
        };
        self.apply_and_focus_new(vec![Operation::InsertParagraph { after_paragraph_id: after, text: String::new() }])
    }

    /// Insert > Page Break at the caret (`insertBreak`).
    pub fn insert_page_break(&mut self) -> bool {
        if !self.can_mutate() || !self.capabilities().page_breaks {
            return false;
        }
        if !self.is_collapsed() {
            self.reject("Use a cursor position, not a text selection, to insert a page break.");
            return false;
        }
        let Some(paragraph) = self.focus_paragraph().cloned() else {
            self.reject("Place the cursor in a paragraph before inserting a page break.");
            return false;
        };
        let offset = self.focus.offset.min(paragraph.text.len());
        let mut operations = vec![Operation::InsertPageBreak { paragraph_id: paragraph.id.clone(), offset }];
        if offset == paragraph.text.len() {
            operations.push(Operation::InsertParagraph { after_paragraph_id: InsertAt::After(paragraph.id.clone()), text: String::new() });
        }
        self.apply_and_focus_new(operations)
    }

    pub fn remove_page_break(&mut self, page_break_id: &str) -> bool {
        self.apply(vec![Operation::RemovePageBreak { page_break_id: page_break_id.into() }])
    }

    /// The table that holds the caret, if any.
    pub fn caret_table(&self) -> Option<&Table> {
        let id = &self.focus.paragraph_id;
        self.doc.tables.iter().find(|t| t.rows.iter().any(|r| r.cells.iter().any(|c| c.paragraph_ids.contains(id))))
    }

    pub fn insert_table(&mut self, rows: usize, columns: usize) -> bool {
        if !self.capabilities().tables || self.caret_table().is_some() {
            return false;
        }
        if !(1..=20).contains(&rows) || !(1..=10).contains(&columns) {
            self.reject("Tables take 1 to 20 rows and 1 to 10 columns.");
            return false;
        }
        let after = self.focus_paragraph().map_or(InsertAt::End, |p| InsertAt::After(p.id.clone()));
        self.apply_and_focus_new(vec![Operation::InsertTable { after_paragraph_id: after, rows, columns, cells: None }])
    }

    pub fn delete_table(&mut self, table_id: &str) -> bool {
        let id = table_id.to_string();
        if !self.apply(vec![Operation::DeleteTable { table_id: id }]) {
            return false;
        }
        let focus = self.clamp(&self.focus);
        self.set_caret(focus, false);
        if let Some(step) = self.undo.back_mut() {
            step.after_anchor = self.anchor.clone();
            step.after_focus = self.focus.clone();
        }
        true
    }

    /// The content box a picture must fit, in points.
    pub fn content_box_points(&self) -> (f64, f64) {
        let l = self.doc.page_layout;
        (l.width_points - l.margin_left_points - l.margin_right_points, l.height_points - l.margin_top_points - l.margin_bottom_points)
    }

    /// Insert > Picture from local PNG or JPEG bytes (`decodeWordImage`).
    pub fn insert_picture(&mut self, bytes: Vec<u8>, name: &str) -> bool {
        if !self.can_mutate() || !self.capabilities().images {
            return false;
        }
        if self.caret_table().is_some() {
            self.reject("Select a body paragraph to insert a picture.");
            return false;
        }
        match picture_operation(bytes, name, self.content_box_points(), self.focus_paragraph().map(|p| p.id.clone())) {
            Ok(operation) => self.apply(vec![operation]),
            Err(reason) => {
                self.reject(reason);
                false
            }
        }
    }

    pub fn delete_picture(&mut self, image_id: &str) -> bool {
        self.apply(vec![Operation::DeleteImage { image_id: image_id.into() }])
    }

    /// The hyperlink under the caret's run.
    pub fn caret_link(&self) -> Option<&Hyperlink> {
        let run = self.caret_run()?;
        self.doc.hyperlinks.iter().find(|l| l.paragraph_id == self.focus.paragraph_id && l.run_ids.contains(&run.id))
    }

    /// Link the selected text, or retarget the link under the caret.
    pub fn set_link(&mut self, target: &str) -> bool {
        if !self.can_mutate() || !self.capabilities().hyperlinks {
            return false;
        }
        if self.tracking {
            self.reject("Turn off paragraph text tracking before changing links.");
            return false;
        }
        let range = TextRange { anchor: self.anchor.clone(), focus: self.focus.clone() };
        if self.is_collapsed() {
            if let Some(link) = self.caret_link().map(|l| l.id.clone()) {
                return self.apply_then(vec![Operation::UpdateHyperlink { hyperlink_id: link, target: target.into() }], Some(range));
            }
            self.reject("Select text within a paragraph before adding a link.");
            return false;
        }
        if self.is_cross() {
            self.reject("Select text within a paragraph before adding a link.");
            return false;
        }
        let (start, end) = self.ordered();
        self.apply_then(
            vec![Operation::SetHyperlink { paragraph_id: start.paragraph_id, start: start.offset, end: end.offset, target: target.into() }],
            Some(range),
        )
    }

    pub fn remove_link(&mut self, hyperlink_id: &str) -> bool {
        let range = TextRange { anchor: self.anchor.clone(), focus: self.focus.clone() };
        self.apply_then(vec![Operation::RemoveHyperlink { hyperlink_id: hyperlink_id.into() }], Some(range))
    }

    // ----- review ---------------------------------------------------------

    pub fn set_tracking(&mut self, on: bool) {
        if self.can_mutate() && self.capabilities().review {
            self.close_undo_group();
            self.tracking = on;
        }
    }

    pub fn set_original_view(&mut self, on: bool) {
        if on && self.doc.original_text.is_none() {
            return;
        }
        self.close_undo_group();
        self.original_view = on;
        self.anchor = self.clamp(&self.anchor);
        self.focus = self.clamp(&self.focus);
    }

    pub fn accept_revision(&mut self, id: &str) -> bool {
        self.apply(vec![Operation::AcceptRevision { revision_id: id.into() }])
    }

    pub fn reject_revision(&mut self, id: &str) -> bool {
        self.apply(vec![Operation::RejectRevision { revision_id: id.into() }])
    }

    pub fn accept_all(&mut self) -> bool {
        self.apply(vec![Operation::AcceptAllRevisions])
    }

    pub fn reject_all(&mut self) -> bool {
        self.apply(vec![Operation::RejectAllRevisions])
    }

    /// Comments attach to the caret's whole paragraph.
    pub fn add_comment(&mut self, text: &str, author: &str) -> bool {
        let (text, author) = (text.trim(), author.trim());
        if text.is_empty() || author.is_empty() {
            self.reject("A comment needs text and an author.");
            return false;
        }
        let Some(paragraph) = self.focus_paragraph().map(|p| p.id.clone()) else { return false };
        self.apply(vec![Operation::AddComment { paragraph_id: paragraph, text: text.into(), author: author.into() }])
    }

    pub fn delete_comment(&mut self, id: &str) -> bool {
        self.apply(vec![Operation::DeleteComment { comment_id: id.into() }])
    }

    fn text_stats(&self) -> (usize, usize) {
        if let Some(stats) = self.stats.get() {
            return stats;
        }
        let stats = (self.doc.text.split_whitespace().count(), self.doc.text.encode_utf16().count());
        self.stats.set(Some(stats));
        stats
    }

    pub fn word_count(&self) -> usize {
        self.text_stats().0
    }

    pub fn text_utf16_len(&self) -> usize {
        self.text_stats().1
    }

    #[cfg(test)]
    pub(crate) fn replace_doc_for_test(&mut self, doc: OfficeDocument) {
        self.doc = doc;
    }
}

/// An insert-image operation for local PNG or JPEG bytes, scaled to fit the
/// content box the way the Electron picture picker does.
pub fn picture_operation(bytes: Vec<u8>, name: &str, (max_w, max_h): (f64, f64), after: Option<String>) -> Result<Operation, String> {
    if bytes.len() > MAX_PICTURE_BYTES {
        return Err("Choose a PNG or JPEG smaller than 8 MB.".into());
    }
    let png = bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let kind = if png {
        ImageType::Png
    } else if bytes.starts_with(&[255, 216]) {
        ImageType::Jpeg
    } else {
        return Err("Only local PNG and JPEG images are supported. SVG and remote images are not inserted.".into());
    };
    let bitmap = inspect_docx_bitmap(&bytes, kind).map_err(message)?;
    let (w, h) = (bitmap.width as f64 * 72.0 / 96.0, bitmap.height as f64 * 72.0 / 96.0);
    let scale = (1.0 / w).max(1.0 / h).max((max_w.max(1.0) / w).min(max_h.max(1.0) / h).min(1.0));
    if w * scale > max_w || h * scale > max_h {
        return Err("This image's aspect ratio cannot fit the current page margins.".into());
    }
    Ok(Operation::InsertImage(ImageInput {
        after_paragraph_id: after.map_or(InsertAt::End, InsertAt::After),
        bytes,
        content_type: kind,
        width_points: w * scale,
        height_points: h * scale,
        alt_text: Some(name.to_string()),
    }))
}

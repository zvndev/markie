//! Incremental structural edits (split, join, range replace) and compact
//! reversible deltas on `DocxDocument` (ENG-9548).
//!
//! Instead of reparsing all of `word/document.xml` and rebuilding the entire
//! `RichDocument` on Enter, Backspace-at-start, Delete-at-end or cross-paragraph
//! deletions, edits splice only the touched sibling paragraphs in place and
//! store their replacement XML in `State::structural_patches`. Untouched
//! paragraphs remain byte-identical in `State::source` until export or a
//! non-incremental operation materializes the package.

use super::display;
use super::edit::*;
use super::parts::{RunFontRule, StyleResolver, read_docx_run_style};
use super::structure::{normalize_docx_range, remove_attribute};
use super::{DerivedInvalidation, DerivedPatch, DocxDocument, PendingRunEdit, State, holds_more_than_paragraphs};
use crate::error::{OfficeError, Result};
use crate::model::*;
use crate::xml::{XMLNS_NAMESPACE, XmlElement, escape_xml_text, parse_xml, utf16_len};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";

fn fail(message: &str) -> OfficeError {
    invalid("unsupported-structure", message)
}

fn non_ws(s: &str) -> bool {
    s.chars().any(|c| !c.is_whitespace())
}

/// Immutable per-paragraph metadata indexed once at `snapshot()` time for
/// editable DOCX documents. Indexed by `base_para_idx`.
#[derive(Clone, Debug)]
pub(crate) struct BaseParaMeta {
    pub start: usize,
    pub end: usize,
    /// Container identity: `0` for `<w:body>`, `> 0` for each `<w:tc>`.
    pub parent_id: u32,
    /// Index of this `<w:p>` among its parent's direct children.
    pub child_index: usize,
    /// Whether non-whitespace sits between the previous `<w:p>` sibling and `start`.
    pub gap_before: bool,
    /// Whether this paragraph satisfies `replace_docx_source_range`'s structural
    /// editing rules once derived markers (`proofErr`/`lastRenderedPageBreak`) are stripped.
    pub can_structural_edit: bool,
    /// If inside a table cell, `(table_idx, row_idx, cell_idx)`.
    pub table_cell: Option<(usize, usize, usize)>,
    /// Ancestor `xmlns:*` bindings below `<w:body>` (`<w:tbl>`, `<w:tr>`, `<w:tc>`), if any.
    pub ancestor_ns: Option<Arc<Vec<(String, String)>>>,
    /// Net byte-length delta of applying all `derived_by_para[base_idx]` patches.
    pub derived_len_delta: isize,
    /// Net byte-length delta of applying non-`proofErr` (`lastRenderedPageBreak` /
    /// `cache_split`) derived patches for `base_idx`.
    pub layout_derived_len_delta: isize,
}

#[derive(Clone, Debug)]
pub(crate) struct PatchedRun {
    pub id: String,
    /// Byte range of `<w:r ...>...</w:r>` inside `PatchedParagraph::xml`.
    pub start: usize,
    pub end: usize,
    pub start_tag_end: usize,
    pub name: String,
    pub namespace: String,
    pub rpr_range: Option<(usize, usize)>,
    /// `(t_start, t_start_tag_end, t_end)` inside `PatchedParagraph::xml`, if present.
    pub t_range: Option<(usize, usize, usize)>,
    pub t_name: String,
    pub xmlns_names: Vec<String>,
    /// Text and `<w:t>` XML when this patched run was created, so returning to
    /// `base_text` keeps the exact tag bytes (ENG-9540 review invariant).
    pub base_text: String,
    pub base_t_xml: String,
    pub font_rule: Option<RunFontRule>,
}

#[derive(Clone, Debug)]
pub(crate) struct PatchedParagraph {
    pub id: String,
    pub xml: String,
    pub name: String,
    pub namespace: String,
    pub start_tag_end: usize,
    pub ppr_range: Option<(usize, usize)>,
    pub w14_id_attrs: Vec<String>,
    pub own_ns: Vec<(String, String)>,
    pub ancestor_ns: Option<Arc<Vec<(String, String)>>>,
    pub parent_id: u32,
    pub table_cell: Option<(usize, usize, usize)>,
    /// True if this patched paragraph still retains raw `<w:proofErr>` markers
    /// (possible after a non-text `FormatRun`/`FormatParagraph`/`FormatRange` edit
    /// while `all_derived_invalidated != All`).
    pub has_proof_err: bool,
    pub runs: Vec<PatchedRun>,
}

#[derive(Clone, Debug)]
pub(crate) struct StructuralPatch {
    pub base_para_start: usize,
    pub base_para_end: usize,
    pub base_start: usize,
    pub base_end: usize,
    pub paragraphs: Vec<PatchedParagraph>,
    pub xml_len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveOrigin {
    Base(usize),
    Patched { patch_key: usize, slot: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NeighborFlags {
    pub drop_before: bool,
    pub drop_after: bool,
    pub joins_previous: bool,
    pub joins_next: bool,
}

impl NeighborFlags {
    fn of(p: &Paragraph) -> Self {
        Self {
            drop_before: p.display.drop_before,
            drop_after: p.display.drop_after,
            joins_previous: p.display.joins_previous,
            joins_next: p.display.joins_next,
        }
    }
    fn apply(self, p: &mut Paragraph) {
        p.display.drop_before = self.drop_before;
        p.display.drop_after = self.drop_after;
        p.display.joins_previous = self.joins_previous;
        p.display.joins_next = self.joins_next;
    }
}

/// Compact, reversible delta for an in-place structural DOCX range edit.
#[derive(Clone, Debug)]
pub struct DocxRangeDelta {
    first: usize,
    current_count: usize,
    restore_paragraphs: Vec<Paragraph>,
    body_block_first: Option<usize>,
    table_cell_loc: Option<(usize, usize, usize, usize)>,
    patch_live_start: usize,
    patch_current_live_count: usize,
    merge_base_start: usize,
    merge_base_end: usize,
    restore_patches: Vec<(usize, StructuralPatch)>,
    restore_pending_edits: Vec<(String, PendingRunEdit)>,
    restore_pending_invalidated: Vec<usize>,
    restore_prev_neighbor: Option<(usize, NeighborFlags)>,
    restore_next_neighbor: Option<NeighborFlags>,
    restore_all_derived_invalidated: DerivedInvalidation,
    restore_materialized_len: usize,
    restore_next_id: u64,
    restore_revision: u64,
    noop_revision_only: bool,
}

impl DocxRangeDelta {
    /// Approximate heap bytes held by this delta, for bounded history accounting.
    pub fn approx_bytes(&self) -> usize {
        let mut bytes = std::mem::size_of::<Self>();
        for p in &self.restore_paragraphs {
            bytes += std::mem::size_of::<Paragraph>()
                + p.id.len()
                + p.text.len()
                + p.original_text.as_ref().map_or(0, String::len)
                + p.runs.len() * std::mem::size_of::<Run>();
            for r in &p.runs {
                bytes += r.id.len() + r.text.len();
            }
            if let Some(orig) = &p.original_runs {
                bytes += orig.len() * std::mem::size_of::<Run>();
                for r in orig {
                    bytes += r.id.len() + r.text.len();
                }
            }
        }
        for (_, sp) in &self.restore_patches {
            bytes += std::mem::size_of::<StructuralPatch>() + sp.xml_len + sp.paragraphs.len() * std::mem::size_of::<PatchedParagraph>();
            for pp in &sp.paragraphs {
                bytes += pp.runs.len() * std::mem::size_of::<PatchedRun>();
            }
        }
        for (id, pe) in &self.restore_pending_edits {
            bytes += id.len() + pe.text.len() + pe.xml.len() + std::mem::size_of::<PendingRunEdit>();
        }
        bytes
    }
}

/// Result metadata from applying or restoring an in-place structural DOCX range edit.
#[derive(Clone, Debug)]
pub struct DocxRangePatch {
    pub inverse: DocxRangeDelta,
    pub selection: TextRange,
    pub first: usize,
    pub old_count: usize,
    pub new_count: usize,
    pub body_block_first: Option<usize>,
    pub table_id: Option<String>,
    pub removed_ids: Vec<String>,
    pub inserted_ids: Vec<String>,
    /// Live paragraph indices (in post-edit coordinates) of immediate neighbors
    /// whose border-join / contextual-spacing display flags changed.
    pub changed_neighbors: Vec<usize>,
    pub word_delta: isize,
    pub utf16_delta: isize,
}

/// Outcome of attempting an in-place structural DOCX range edit.
#[derive(Clone, Debug)]
pub enum InPlaceRangeOutcome {
    /// Selected text already matched `text`; no mutation occurred, caret moves to `selection`.
    NoOp(TextRange),
    /// Applied incrementally in place.
    Applied(Box<DocxRangePatch>),
    /// Edge case outside the incremental structural subset; caller should fall back to
    /// `replace_docx_range` to preserve canonical handling and error messages.
    Fallback,
}

fn xmlns_attrs(node: &XmlElement) -> Vec<(String, String)> {
    node.attributes
        .iter()
        .filter(|a| a.namespace == XMLNS_NAMESPACE)
        .map(|a| (a.name.clone(), a.value.clone()))
        .collect()
}

fn has_source_gaps(source: &str, node: &XmlElement) -> bool {
    let mut cursor = node.start_tag_end;
    for child in &node.children {
        if non_ws(&source[cursor..child.start]) {
            return true;
        }
        cursor = child.end;
    }
    !node.self_closing() && non_ws(&source[cursor..node.end_tag_start])
}

/// Index base paragraph spans, parent ownership, sibling indices, gap flags,
/// namespace scopes, and structural-edit eligibility in one pass during `snapshot()`.
pub(crate) fn collect_base_para_meta(
    state: &State,
    root: &XmlElement,
    fields: &FieldScan,
    derived_by_para: &HashMap<usize, Vec<DerivedPatch>>,
    para_starts: &[(usize, String)],
    table_index: &HashMap<usize, usize>,
) -> (Vec<(String, String)>, Vec<BaseParaMeta>, isize, isize) {
    let source = state.source.as_str();
    let mut body_ns = xmlns_attrs(root);
    let body = word_child(Some(root), "body").expect("body");
    body_ns.extend(xmlns_attrs(body));

    struct RawMeta {
        parent_id: u32,
        child_index: usize,
        gap_before: bool,
        table_cell: Option<(usize, usize, usize)>,
        ancestor_ns: Option<Arc<Vec<(String, String)>>>,
        node_start: usize,
        node_end: usize,
        can_structural_edit: bool,
    }

    let check_structural = |p: &XmlElement| -> bool {
        // A locked run can look like plain text, as hidden text does.
        if fields.paragraphs.contains(&p.start) || state.locks.holds(p.start) || state.locks.any_in(p.start, p.end) {
            return false;
        }
        let raw_p = &source[p.start..p.end];
        if has_source_gaps(source, p) || raw_p.contains("<!--") {
            return false;
        }
        if word_child(word_child(Some(p), "pPr"), "sectPr").is_some() {
            return false;
        }
        if p.children.iter().any(|n| !is_word(n, "pPr") && !is_word(n, "r") && !is_word(n, "proofErr")) {
            return false;
        }
        for run in p.children.iter().filter(|n| is_word(n, "r")) {
            let t_count = run.children.iter().filter(|n| is_word(n, "t")).count();
            if t_count > 1 && !cached_text_run(run) {
                return false;
            }
            if run.children.iter().any(|n| !is_word(n, "rPr") && !is_word(n, "t") && !is_word(n, "lastRenderedPageBreak")) {
                return false;
            }
        }
        true
    };

    let mut by_start: HashMap<usize, RawMeta> = HashMap::with_capacity(para_starts.len());
    let mut next_parent_id: u32 = 1;
    for (child_index, child) in body.children.iter().enumerate() {
        if is_word(child, "p") {
            let gap_before = child_index > 0
                && is_word(&body.children[child_index - 1], "p")
                && non_ws(&source[body.children[child_index - 1].end..child.start]);
            by_start.insert(
                child.start,
                RawMeta {
                    parent_id: 0,
                    child_index,
                    gap_before,
                    table_cell: None,
                    ancestor_ns: None,
                    node_start: child.start,
                    node_end: child.end,
                    can_structural_edit: check_structural(child),
                },
            );
        } else if is_word(child, "tbl") {
            let Some(&table_idx) = table_index.get(&child.start) else { continue };
            let tbl_ns = xmlns_attrs(child);
            for (row_idx, row) in child.children.iter().filter(|n| is_word(n, "tr")).enumerate() {
                let row_ns = xmlns_attrs(row);
                for (cell_idx, cell) in row.children.iter().filter(|n| is_word(n, "tc")).enumerate() {
                    let pid = next_parent_id;
                    next_parent_id += 1;
                    let cell_ns = xmlns_attrs(cell);
                    let ancestor_ns = if tbl_ns.is_empty() && row_ns.is_empty() && cell_ns.is_empty() {
                        None
                    } else {
                        let mut combined = Vec::with_capacity(tbl_ns.len() + row_ns.len() + cell_ns.len());
                        combined.extend(tbl_ns.iter().cloned());
                        combined.extend(row_ns.iter().cloned());
                        combined.extend(cell_ns);
                        Some(Arc::new(combined))
                    };
                    // The fast path updates a cell's paragraphs, not the list of blocks one
                    // with a nested table has.
                    let plain = !holds_more_than_paragraphs(cell);
                    for (c_idx, p) in cell.children.iter().enumerate() {
                        if !is_word(p, "p") {
                            continue;
                        }
                        let gap_before = c_idx > 0
                            && is_word(&cell.children[c_idx - 1], "p")
                            && non_ws(&source[cell.children[c_idx - 1].end..p.start]);
                        by_start.insert(
                            p.start,
                            RawMeta {
                                parent_id: pid,
                                child_index: c_idx,
                                gap_before,
                                table_cell: Some((table_idx, row_idx, cell_idx)),
                                ancestor_ns: ancestor_ns.clone(),
                                node_start: p.start,
                                node_end: p.end,
                                can_structural_edit: plain && check_structural(p),
                            },
                        );
                    }
                }
            }
        }
    }

    let mut base_paras = Vec::with_capacity(para_starts.len());
    let mut total_derived_delta: isize = 0;
    let mut total_layout_derived_delta: isize = 0;
    for (base_idx, (start, _)) in para_starts.iter().enumerate() {
        let (derived_len_delta, layout_derived_len_delta): (isize, isize) = derived_by_para
            .get(&base_idx)
            .map(|dps| {
                let mut all = 0isize;
                let mut layout = 0isize;
                for dp in dps {
                    let d = dp.replacement.len() as isize - (dp.end - dp.start) as isize;
                    all += d;
                    if !dp.is_proof_err {
                        layout += d;
                    }
                }
                (all, layout)
            })
            .unwrap_or((0, 0));
        total_derived_delta += derived_len_delta;
        total_layout_derived_delta += layout_derived_len_delta;
        if let Some(m) = by_start.remove(start) {
            base_paras.push(BaseParaMeta {
                start: m.node_start,
                end: m.node_end,
                parent_id: m.parent_id,
                child_index: m.child_index,
                gap_before: m.gap_before,
                can_structural_edit: m.can_structural_edit,
                table_cell: m.table_cell,
                ancestor_ns: m.ancestor_ns,
                derived_len_delta,
                layout_derived_len_delta,
            });
        } else {
            // A paragraph that isn't directly in the body or one of its tables' cells: in a
            // text box, a nested table or a content control. Those are locked.
            base_paras.push(BaseParaMeta {
                start: *start,
                end: *start,
                parent_id: u32::MAX,
                child_index: 0,
                gap_before: true,
                can_structural_edit: false,
                table_cell: None,
                ancestor_ns: None,
                derived_len_delta,
                layout_derived_len_delta,
            });
        }
    }
    (body_ns, base_paras, total_derived_delta, total_layout_derived_delta)
}

fn ancestor_ns_scope<'a>(
    body_ns: &'a [(String, String)],
    ancestor_ns: Option<&'a [(String, String)]>,
    own_ns: &'a [(String, String)],
) -> (Vec<String>, BTreeMap<String, String>) {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut ordered: Vec<String> = Vec::new();
    for (name, value) in body_ns.iter().chain(ancestor_ns.unwrap_or(&[]).iter()).chain(own_ns.iter()) {
        if map.insert(name.clone(), value.clone()).is_none() {
            ordered.push(name.clone());
        }
    }
    (ordered, map)
}

fn wrap_with_ns(ordered_ns: &[String], ns_map: &BTreeMap<String, String>, xml: &str) -> Result<(String, usize)> {
    let mut wrap_open = String::from("<_mwrap");
    for name in ordered_ns {
        wrap_open.push_str(&format!(" {name}=\"{}\"", escape_xml_text(&ns_map[name])?.replace('"', "&quot;")));
    }
    wrap_open.push('>');
    let shift = wrap_open.len();
    let wrapped = format!("{wrap_open}{xml}</_mwrap>");
    Ok((wrapped, shift))
}

#[allow(clippy::too_many_arguments)]
fn parse_patched_paragraph_xml(
    xml: String,
    para_id: String,
    run_ids: &[String],
    run_font_rules: &[Option<RunFontRule>],
    ancestor_ns: Option<Arc<Vec<(String, String)>>>,
    parent_id: u32,
    table_cell: Option<(usize, usize, usize)>,
    body_ns: &[(String, String)],
) -> Result<(PatchedParagraph, XmlElement, usize)> {
    let (ordered_anc, anc_map) = ancestor_ns_scope(body_ns, ancestor_ns.as_deref().map(Vec::as_slice), &[]);
    let (wrapped, shift) = wrap_with_ns(&ordered_anc, &anc_map, &xml)?;
    let root = parse_xml(&wrapped)?;
    let p = root.children.first().ok_or_else(|| invalid("invalid-edit", "Failed to parse paragraph fragment."))?.clone();

    let ppr_range = word_child(Some(&p), "pPr").map(|n| (n.start - shift, n.end - shift));
    let w14_id_attrs: Vec<String> = p
        .attributes
        .iter()
        .filter(|a| a.namespace == W14 && (a.local_name == "paraId" || a.local_name == "textId"))
        .map(|a| a.name.clone())
        .collect();
    let own_ns = xmlns_attrs(&p);
    let has_proof_err = p.children.iter().any(|n| is_word(n, "proofErr"));

    let xml_runs: Vec<&XmlElement> = p.children.iter().filter(|n| is_word(n, "r")).collect();
    let mut runs = Vec::with_capacity(xml_runs.len());
    for (r_idx, r) in xml_runs.iter().enumerate() {
        let run_id = run_ids.get(r_idx).cloned().unwrap_or_default();
        let font_rule = run_font_rules.get(r_idx).cloned().flatten();
        let t_node = word_child(Some(r), "t");
        let (t_range, t_name, base_text, base_t_xml) = match t_node {
            Some(t) => {
                let ts = t.start - shift;
                let tse = t.start_tag_end - shift;
                let te = t.end - shift;
                (Some((ts, tse, te)), t.name.clone(), t.text.clone(), xml[ts..te].to_string())
            }
            None => (None, String::new(), String::new(), String::new()),
        };
        let rpr_range = word_child(Some(r), "rPr").map(|n| (n.start - shift, n.end - shift));
        let xmlns_names = r.attributes.iter().filter(|a| a.namespace == XMLNS_NAMESPACE).map(|a| a.name.clone()).collect();
        runs.push(PatchedRun {
            id: run_id,
            start: r.start - shift,
            end: r.end - shift,
            start_tag_end: r.start_tag_end - shift,
            name: r.name.clone(),
            namespace: r.namespace.clone(),
            rpr_range,
            t_range,
            t_name,
            xmlns_names,
            base_text,
            base_t_xml,
            font_rule,
        });
    }

    let pat = PatchedParagraph {
        id: para_id,
        xml,
        name: p.name.clone(),
        namespace: p.namespace.clone(),
        start_tag_end: p.start_tag_end - shift,
        ppr_range,
        w14_id_attrs,
        own_ns,
        ancestor_ns,
        parent_id,
        table_cell,
        has_proof_err,
        runs,
    };
    Ok((pat, p, shift))
}

/// Materialize a single untouched base paragraph (applying its derived-marker
/// removals and any pending run edits) and parse just that one `<w:p>` into a
/// `PatchedParagraph`.
fn materialize_base_paragraph(state: &State, doc_para: &Paragraph, base_idx: usize, strip_proof_err: bool) -> Result<PatchedParagraph> {
    let meta = &state.edit_index.base_paras[base_idx];
    let base_xml = &state.source[meta.start..meta.end];

    let mut local_patches: Vec<(usize, usize, &str)> = Vec::new();
    if let Some(derived) = state.edit_index.derived_by_para.get(&base_idx) {
        for dp in derived {
            if (strip_proof_err || !dp.is_proof_err)
                && !dp.cache_split_run_id.as_ref().is_some_and(|id| state.pending_edits.contains_key(id))
            {
                local_patches.push((dp.start - meta.start, dp.end - meta.start, dp.replacement.as_str()));
            }
        }
    }
    for run in &doc_para.runs {
        if let Some(pe) = state.pending_edits.get(&run.id) {
            local_patches.push((pe.start - meta.start, pe.end - meta.start, pe.xml.as_str()));
        }
    }

    let xml = if local_patches.is_empty() {
        base_xml.to_string()
    } else {
        local_patches.sort_by_key(|p| p.0);
        let mut out = String::with_capacity(base_xml.len());
        let mut cursor = 0;
        for (s, e, text) in local_patches {
            out.push_str(&base_xml[cursor..s]);
            out.push_str(text);
            cursor = e;
        }
        out.push_str(&base_xml[cursor..]);
        out
    };

    let run_ids: Vec<String> = doc_para.runs.iter().map(|r| r.id.clone()).collect();
    let run_font_rules: Vec<Option<RunFontRule>> =
        run_ids.iter().map(|id| state.edit_index.run_nodes.get(id).and_then(|n| n.font_rule.clone())).collect();
    let (pat, _, _) = parse_patched_paragraph_xml(
        xml,
        doc_para.id.clone(),
        &run_ids,
        &run_font_rules,
        meta.ancestor_ns.clone(),
        meta.parent_id,
        meta.table_cell,
        &state.edit_index.body_ns,
    )?;
    Ok(pat)
}

fn ppr_slice(p: &PatchedParagraph) -> &str {
    match p.ppr_range {
        Some((a, b)) => &p.xml[a..b],
        None => "",
    }
}

fn para_open_tag(p: &PatchedParagraph, strip_w14: bool) -> String {
    let raw_open = &p.xml[..p.start_tag_end];
    let mut opening = match raw_open.strip_suffix("/>") {
        Some(o) => format!("{o}>"),
        None => raw_open.to_string(),
    };
    if strip_w14 {
        for attr_name in &p.w14_id_attrs {
            opening = remove_attribute(&opening, attr_name);
        }
    }
    opening
}

struct BuiltRun {
    xml: String,
    start_tag_end: usize,
    name: String,
    namespace: String,
    rpr_range: Option<(usize, usize)>,
    t_range: Option<(usize, usize, usize)>,
    t_name: String,
    xmlns_names: Vec<String>,
    base_text: String,
    base_t_xml: String,
    font_rule: Option<RunFontRule>,
    model: Run,
}

fn build_verbatim_run(src_para: &PatchedParagraph, src_run: &PatchedRun, src_model: &Run) -> BuiltRun {
    let xml = src_para.xml[src_run.start..src_run.end].to_string();
    let offset = src_run.start;
    let t_range = src_run.t_range.map(|(a, b, c)| (a - offset, b - offset, c - offset));
    let base_t_xml = t_range.map(|(a, _, c)| xml[a..c].to_string()).unwrap_or_default();
    BuiltRun {
        xml,
        start_tag_end: src_run.start_tag_end - offset,
        name: src_run.name.clone(),
        namespace: src_run.namespace.clone(),
        rpr_range: src_run.rpr_range.map(|(a, b)| (a - offset, b - offset)),
        t_range,
        t_name: src_run.t_name.clone(),
        xmlns_names: src_run.xmlns_names.clone(),
        base_text: src_model.text.clone(),
        base_t_xml,
        font_rule: src_run.font_rule.clone(),
        model: src_model.clone(),
    }
}

fn build_sliced_run(src_para: &PatchedParagraph, src_run: &PatchedRun, src_model: &Run, new_text: &str) -> Result<BuiltRun> {
    let (ts, tse, te) = src_run.t_range.ok_or_else(|| invalid("invalid-edit", "Missing text node in sliced run."))?;
    let prefix = &src_para.xml[src_run.start..ts];
    let t_open = preserve_space(&src_para.xml[ts..tse]);
    let escaped = escape_xml_text(new_text)?;
    let suffix = &src_para.xml[te..src_run.end];

    let mut xml = String::with_capacity(prefix.len() + t_open.len() + escaped.len() + src_run.t_name.len() + 3 + suffix.len());
    xml.push_str(prefix);
    let new_ts = xml.len();
    xml.push_str(&t_open);
    let new_tse = xml.len();
    xml.push_str(&escaped);
    xml.push_str("</");
    xml.push_str(&src_run.t_name);
    xml.push('>');
    let new_te = xml.len();
    xml.push_str(suffix);

    let offset = src_run.start;
    let rpr_range = src_run.rpr_range.map(|(a, b)| {
        if b <= ts {
            (a - offset, b - offset)
        } else {
            let delta = new_te as isize - (te - offset) as isize;
            (((a - offset) as isize + delta) as usize, ((b - offset) as isize + delta) as usize)
        }
    });
    let mut model = src_model.clone();
    model.text = new_text.to_string();
    if let Some(resolved) = &mut model.resolved_style
        && let Some(rule) = &src_run.font_rule
    {
        resolved.font_family = rule.resolve(new_text);
    }
    let base_t_xml = xml[new_ts..new_te].to_string();
    Ok(BuiltRun {
        xml,
        start_tag_end: src_run.start_tag_end - offset,
        name: src_run.name.clone(),
        namespace: src_run.namespace.clone(),
        rpr_range,
        t_range: Some((new_ts, new_tse, new_te)),
        t_name: src_run.t_name.clone(),
        xmlns_names: src_run.xmlns_names.clone(),
        base_text: new_text.to_string(),
        base_t_xml,
        font_rule: src_run.font_rule.clone(),
        model,
    })
}

fn build_inserted_run(
    proto_para: &PatchedParagraph,
    proto_run: &PatchedRun,
    proto_model: &Run,
    value: &str,
    ordered_ns: &[String],
    namespaces: &BTreeMap<String, String>,
) -> Result<BuiltRun> {
    let mut base = build_sliced_run(proto_para, proto_run, proto_model, value)?;
    let mut bindings = String::new();
    let mut added_ns: Vec<String> = Vec::new();
    for name in ordered_ns.iter().filter(|n| !base.xmlns_names.iter().any(|e| e == *n)) {
        bindings.push_str(&format!(" {name}=\"{}\"", escape_xml_text(&namespaces[name])?.replace('"', "&quot;")));
        added_ns.push(name.clone());
    }
    if !bindings.is_empty() {
        let name_end = base.xml[1..].find(|c: char| c.is_whitespace() || c == '/' || c == '>').map_or(base.xml.len(), |i| i + 1);
        let shift = bindings.len();
        base.xml.insert_str(name_end, &bindings);
        base.start_tag_end += shift;
        base.rpr_range = base.rpr_range.map(|(a, b)| (a + shift, b + shift));
        base.t_range = base.t_range.map(|(a, b, c)| (a + shift, b + shift, c + shift));
        base.xmlns_names.extend(added_ns);
    }
    base.model.can_edit = true;
    Ok(base)
}

fn fragment_runs(para: &PatchedParagraph, model: &Paragraph, from: usize, to: usize) -> Result<Vec<BuiltRun>> {
    let mut cursor = 0usize;
    let mut out = Vec::new();
    for (src_run, src_model) in para.runs.iter().zip(&model.runs) {
        let value = &src_model.text;
        if value.is_empty() {
            if cursor >= from && cursor < to {
                out.push(build_verbatim_run(para, src_run, src_model));
            }
            continue;
        }
        let a = from.saturating_sub(cursor);
        let b = value.len().min(to.saturating_sub(cursor));
        cursor += value.len();
        if a >= b {
            continue;
        }
        if a == 0 && b == value.len() {
            out.push(build_verbatim_run(para, src_run, src_model));
        } else {
            out.push(build_sliced_run(para, src_run, src_model, &value[a..b])?);
        }
    }
    Ok(out)
}

fn pair_neighbor_join(paragraphs: &mut [Paragraph], a: usize, b: usize) {
    let same_style = paragraphs[a].style_id == paragraphs[b].style_id;
    let drop_after = same_style && paragraphs[a].display.contextual_spacing;
    let drop_before = same_style && paragraphs[b].display.contextual_spacing;
    let (da, db) = (&paragraphs[a].display, &paragraphs[b].display);
    let joins = (!da.borders.is_empty() || da.shading.is_some()) && da.borders == db.borders && da.shading == db.shading && da.indent == db.indent;
    paragraphs[a].display.drop_after |= drop_after;
    paragraphs[b].display.drop_before |= drop_before;
    paragraphs[a].display.joins_next |= joins;
    paragraphs[b].display.joins_previous |= joins;
}

fn recompute_local_neighbors(
    doc: &mut RichDocument,
    first: usize,
    count: usize,
    body_block_first: Option<usize>,
    table_cell_loc: Option<(usize, usize, usize, usize)>,
) -> (Option<(usize, NeighborFlags)>, Option<NeighborFlags>, Vec<usize>) {
    // A neighbor with a text box is followed by the box's paragraphs in
    // `paragraphs`, so it is looked up by identity, nearest first.
    let cell = table_cell_loc.map(|(t, r, c, start)| (&doc.tables[t].rows[r].cells[c].paragraph_ids, start));
    let body_paragraph = |at: Option<usize>| match doc.blocks.get(at?) {
        Some(Block::Paragraph(id)) => Some(id),
        _ => None,
    };
    let (prev_id, next_id) = match (body_block_first, cell) {
        (Some(b0), _) => (body_paragraph(b0.checked_sub(1)), body_paragraph(Some(b0 + count))),
        (None, Some((ids, start))) => (start.checked_sub(1).and_then(|i| ids.get(i)), ids.get(start + count)),
        _ => (None, None),
    };
    let prev_idx = prev_id.and_then(|id| doc.paragraphs[..first].iter().rposition(|p| &p.id == id));
    let next_idx = next_id.and_then(|id| doc.paragraphs[first + count..].iter().position(|p| &p.id == id)).map(|i| first + count + i);
    let old_prev = prev_idx.map(|i| (i, NeighborFlags::of(&doc.paragraphs[i])));
    let old_next = next_idx.map(|i| NeighborFlags::of(&doc.paragraphs[i]));

    if let Some(i) = prev_idx {
        doc.paragraphs[i].display.drop_after = false;
        doc.paragraphs[i].display.joins_next = false;
    }
    for i in first..first + count {
        doc.paragraphs[i].display.drop_before = false;
        doc.paragraphs[i].display.drop_after = false;
        doc.paragraphs[i].display.joins_previous = false;
        doc.paragraphs[i].display.joins_next = false;
    }
    if let Some(i) = next_idx {
        doc.paragraphs[i].display.drop_before = false;
        doc.paragraphs[i].display.joins_previous = false;
    }

    if let Some(i) = prev_idx {
        pair_neighbor_join(&mut doc.paragraphs, i, first);
    }
    for i in first..first + count.saturating_sub(1) {
        pair_neighbor_join(&mut doc.paragraphs, i, i + 1);
    }
    if let Some(i) = next_idx {
        pair_neighbor_join(&mut doc.paragraphs, first + count - 1, i);
    }

    let mut changed_neighbors = Vec::new();
    if let Some((i, old)) = old_prev
        && NeighborFlags::of(&doc.paragraphs[i]) != old
    {
        changed_neighbors.push(i);
    }
    if let (Some(i), Some(old)) = (next_idx, old_next)
        && NeighborFlags::of(&doc.paragraphs[i]) != old
    {
        changed_neighbors.push(i);
    }
    (old_prev, old_next, changed_neighbors)
}

fn rebuild_origins_for_base_range(
    base_start: usize,
    base_end: usize,
    patches: &BTreeMap<usize, StructuralPatch>,
) -> Vec<LiveOrigin> {
    let mut out = Vec::new();
    let mut b = base_start;
    while b < base_end {
        if let Some(sp) = patches.get(&b) {
            for slot in 0..sp.paragraphs.len() {
                out.push(LiveOrigin::Patched { patch_key: b, slot });
            }
            b = sp.base_para_end;
        } else {
            out.push(LiveOrigin::Base(b));
            b += 1;
        }
    }
    out
}

fn remove_patch_run_locs(locs: &mut HashMap<String, (usize, usize, usize)>, sp: &StructuralPatch) {
    for para in &sp.paragraphs {
        for run in &para.runs {
            locs.remove(&run.id);
        }
    }
}

fn insert_patch_run_locs(locs: &mut HashMap<String, (usize, usize, usize)>, patch_key: usize, sp: &StructuralPatch) {
    for (slot, para) in sp.paragraphs.iter().enumerate() {
        for (r_idx, run) in para.runs.iter().enumerate() {
            locs.insert(run.id.clone(), (patch_key, slot, r_idx));
        }
    }
}

fn splice_doc_text(doc: &mut RichDocument, first: usize, old_count: usize, new_paragraphs: &[Paragraph]) -> (isize, isize) {
    let old_words: isize = doc.paragraphs[first..first + old_count].iter().map(|p| p.text.split_whitespace().count() as isize).sum();
    let old_utf16: isize = doc.paragraphs[first..first + old_count].iter().map(|p| p.text.encode_utf16().count() as isize).sum();
    let new_words: isize = new_paragraphs.iter().map(|p| p.text.split_whitespace().count() as isize).sum();
    let new_utf16: isize = new_paragraphs.iter().map(|p| p.text.encode_utf16().count() as isize).sum();

    let text_start: usize = doc.paragraphs[..first].iter().map(|p| p.text.len() + 1).sum();
    let old_text_bytes: usize = doc.paragraphs[first..first + old_count].iter().map(|p| p.text.len()).sum::<usize>() + old_count.saturating_sub(1);
    let new_text_joined: String = new_paragraphs.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n");
    doc.text.replace_range(text_start..text_start + old_text_bytes, &new_text_joined);

    if let Some(orig) = &mut doc.original_text {
        let orig_start: usize = doc.paragraphs[..first].iter().map(|p| p.original_text.as_deref().map_or(0, str::len) + 1).sum();
        let old_orig_bytes: usize = doc.paragraphs[first..first + old_count]
            .iter()
            .map(|p| p.original_text.as_deref().map_or(0, str::len))
            .sum::<usize>()
            + old_count.saturating_sub(1);
        let new_orig_joined: String = new_paragraphs.iter().map(|p| p.original_text.as_deref().unwrap_or("")).collect::<Vec<_>>().join("\n");
        orig.replace_range(orig_start..orig_start + old_orig_bytes, &new_orig_joined);
    }

    let word_delta = new_words - old_words;
    let utf16_delta = (new_utf16 + new_paragraphs.len() as isize) - (old_utf16 + old_count as isize);
    (word_delta, utf16_delta)
}

fn shift_sections(pages: &mut PageSetup, block_first: usize, delta: isize) {
    if delta == 0 {
        return;
    }
    for section in &mut pages.sections {
        if section.end > block_first {
            section.end = (section.end as isize + delta) as usize;
        }
    }
}

fn resolve_run_look(
    resolver: &StyleResolver,
    table_run: &[&XmlElement],
    owner_style_id: Option<&str>,
    rpr_props: Option<&XmlElement>,
    run_text: &str,
    prev_note_mark: Option<String>,
) -> (RunStyle, RunStyle, Option<RunFontRule>, RunDisplay) {
    let r_style = val(word_child(rpr_props, "rStyle"));
    let style = read_docx_run_style(rpr_props);
    let (resolved, font_rule) = resolver.run_with_font_rule(table_run, owner_style_id, r_style, &style, rpr_props, run_text);
    let mut display = display::run_display(resolver, table_run, owner_style_id, r_style, rpr_props);
    display.note_mark = prev_note_mark;
    (style, resolved, font_rule, display)
}

fn resolve_built_run(
    resolver: &StyleResolver,
    table_run: &[&XmlElement],
    owner_style_id: Option<&str>,
    ordered_ns: &[String],
    ns_map: &BTreeMap<String, String>,
    br: &mut BuiltRun,
) -> Result<()> {
    let parsed_run = match br.rpr_range {
        Some((a, b)) => {
            let snippet = format!("{}{}</{}>", &br.xml[..br.start_tag_end], &br.xml[a..b], br.name);
            let (wrapped, _) = wrap_with_ns(ordered_ns, ns_map, &snippet)?;
            let root = parse_xml(&wrapped)?;
            root.children.into_iter().next()
        }
        None => None,
    };
    let props = word_child(parsed_run.as_ref(), "rPr");
    let (style, resolved, font_rule, display) = resolve_run_look(
        resolver,
        table_run,
        owner_style_id,
        props,
        &br.model.text,
        br.model.display.note_mark.clone(),
    );
    br.model.style = style;
    br.model.resolved_style = Some(resolved);
    br.model.display = display;
    br.font_rule = font_rule;
    Ok(())
}

fn has_non_bullet_list(p: &Paragraph) -> bool {
    p.list_number.is_some()
        || p.list_kind == Some(ListKind::Numbered)
        || (p.display.marker.is_some() && p.list_kind != Some(ListKind::Bullet))
}

impl State {
    pub(crate) fn is_base_para_patched(&self, base_idx: usize) -> bool {
        self.structural_patches
            .range(..=base_idx)
            .next_back()
            .is_some_and(|(_, sp)| base_idx < sp.base_para_end)
    }

    /// Exact byte length currently occupied in the materialized XML by base
    /// paragraphs `base_para_start..base_para_end` (including any gaps inside
    /// that span, active structural patches, derived removals, and pending run edits).
    pub(crate) fn region_materialized_len(&self, base_para_start: usize, base_para_end: usize) -> usize {
        let base_start = self.edit_index.base_paras[base_para_start].start;
        let base_end = self.edit_index.base_paras[base_para_end - 1].end;
        let mut len = (base_end - base_start) as isize;
        let mut b = base_para_start;
        while b < base_para_end {
            if let Some(sp) = self.structural_patches.get(&b) {
                len += sp.xml_len as isize - (sp.base_end - sp.base_start) as isize;
                b = sp.base_para_end;
            } else {
                let include_all = self.all_derived_invalidated == DerivedInvalidation::All || self.pending_invalidated.contains(&b);
                let include_layout = include_all || self.all_derived_invalidated == DerivedInvalidation::LayoutOnly;
                if include_layout && let Some(derived) = self.edit_index.derived_by_para.get(&b) {
                    for dp in derived {
                        if (include_all || !dp.is_proof_err)
                            && !dp.cache_split_run_id.as_ref().is_some_and(|id| self.pending_edits.contains_key(id))
                        {
                            len += dp.replacement.len() as isize - (dp.end - dp.start) as isize;
                        }
                    }
                }
                b += 1;
            }
        }
        for pe in self.pending_edits.values() {
            if pe.start >= base_start && pe.end <= base_end {
                len += pe.xml.len() as isize - (pe.end - pe.start) as isize;
            }
        }
        len as usize
    }

    /// Byte-length delta of upgrading `all_derived_invalidated` from `from` to `to`
    /// across all base paragraphs outside `skip_range`, existing `structural_patches`,
    /// and `pending_invalidated`.
    pub(crate) fn unaccounted_derived_len_delta(
        &self,
        from: DerivedInvalidation,
        to: DerivedInvalidation,
        skip_range: std::ops::Range<usize>,
    ) -> isize {
        if to <= from {
            return 0;
        }
        let total_at = |lvl: DerivedInvalidation| match lvl {
            DerivedInvalidation::None => 0,
            DerivedInvalidation::LayoutOnly => self.edit_index.total_layout_derived_len_delta,
            DerivedInvalidation::All => self.edit_index.total_derived_len_delta,
        };
        let para_at = |b: usize, lvl: DerivedInvalidation| {
            let m = &self.edit_index.base_paras[b];
            match lvl {
                DerivedInvalidation::None => 0,
                DerivedInvalidation::LayoutOnly => m.layout_derived_len_delta,
                DerivedInvalidation::All => m.derived_len_delta,
            }
        };
        let mut delta = total_at(to) - total_at(from);
        for b in skip_range.clone() {
            delta -= para_at(b, to) - para_at(b, from);
        }
        for sp in self.structural_patches.values() {
            for b in sp.base_para_start..sp.base_para_end {
                if !skip_range.contains(&b) {
                    delta -= para_at(b, to) - para_at(b, from);
                }
            }
        }
        for &b in &self.pending_invalidated {
            if !skip_range.contains(&b) && !self.is_base_para_patched(b) {
                delta -= para_at(b, to) - para_at(b, from);
            }
        }
        delta
    }
}

struct SingleParaSplice {
    body_block_first: Option<usize>,
    table_cell_loc: Option<(usize, usize, usize, usize)>,
    table_id: Option<String>,
    merge_base_start: usize,
    merge_base_end: usize,
    patch_live_start: usize,
    patch_old_live_end: usize,
    prefix_patched: Vec<PatchedParagraph>,
    suffix_patched: Vec<PatchedParagraph>,
    table_cell: Option<(usize, usize, usize)>,
}

struct SplicePlan {
    first: usize,
    last: usize,
    body_block_first: Option<usize>,
    table_cell_loc: Option<(usize, usize, usize, usize)>,
    table_id: Option<String>,
    merge_base_start: usize,
    merge_base_end: usize,
    patch_live_start: usize,
    patch_old_live_end: usize,
    prefix_patched: Vec<PatchedParagraph>,
    suffix_patched: Vec<PatchedParagraph>,
    new_patched_paras: Vec<PatchedParagraph>,
    new_models: Vec<Paragraph>,
    next_id: u64,
    target_derived: DerivedInvalidation,
    selection: TextRange,
    size_limit_msg: &'static str,
}

impl DocxDocument {
    /// Attempt an atomic source-preserving structural range edit (Enter,
    /// Backspace/Delete across paragraph boundaries, cross-paragraph selection
    /// delete, multi-line paste) incrementally in place.
    pub fn replace_range_in_place(&mut self, range: &TextRange, text: &str) -> Result<InPlaceRangeOutcome> {
        if !self.doc.can_edit {
            return Err(invalid("read-only", "This package cannot be safely edited by the current engine."));
        }
        if utf16_len(text) > 200_000 || text.contains(['\r', '\t']) {
            return Err(invalid("invalid-edit", "Range replacement requires LF-normalized text without tabs."));
        }
        escape_xml_text(text)?;
        let (start, end) = normalize_docx_range(&self.doc.paragraphs, range)?;
        let first = self.doc.paragraphs.iter().position(|p| p.id == start.paragraph_id).unwrap();
        let last = self.doc.paragraphs.iter().position(|p| p.id == end.paragraph_id).unwrap();
        let old_count = last + 1 - first;

        // No-op check (identical to `replace_docx_range`).
        let selected: Vec<&str> = self.doc.paragraphs[first..=last]
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let a = if i == 0 { start.offset } else { 0 };
                let b = if i == old_count - 1 { end.offset } else { p.text.len() };
                &p.text[a..b.max(a)]
            })
            .collect();
        if selected.join("\n") == text {
            return Ok(InPlaceRangeOutcome::NoOp(TextRange { anchor: end.clone(), focus: end }));
        }

        if self.state.live_origins.len() != self.doc.paragraphs.len() {
            return Ok(InPlaceRangeOutcome::Fallback);
        }

        // Fall back for zero-run first paragraph or list changes that could shift
        // list numbering in or after the edited range (including a bullet item that
        // resets a deeper numbered level in a following paragraph).
        let lines: Vec<&str> = text.split('\n').collect();
        if self.doc.paragraphs[first].runs.is_empty() || self.state.edit_index.style_resolver.is_none() {
            return Ok(InPlaceRangeOutcome::Fallback);
        }
        let mut has_bullet_in_range = false;
        for p in &self.doc.paragraphs[first..=last] {
            if has_non_bullet_list(p) {
                return Ok(InPlaceRangeOutcome::Fallback);
            }
            if p.list_kind == Some(ListKind::Bullet) {
                has_bullet_in_range = true;
            }
        }
        if has_bullet_in_range && self.doc.paragraphs[(last + 1)..].iter().any(has_non_bullet_list) {
            return Ok(InPlaceRangeOutcome::Fallback);
        }

        // Verify structural editability, shared parent, consecutive siblings, and no gaps.
        type ParentContainer = (u32, Option<(usize, usize, usize)>);
        let origin_parent = |origin: LiveOrigin| -> Option<ParentContainer> {
            match origin {
                LiveOrigin::Base(b) => {
                    let m = self.state.edit_index.base_paras.get(b)?;
                    m.can_structural_edit.then_some((m.parent_id, m.table_cell))
                }
                LiveOrigin::Patched { patch_key, slot } => {
                    let p = self.state.structural_patches.get(&patch_key)?.paragraphs.get(slot)?;
                    Some((p.parent_id, p.table_cell))
                }
            }
        };
        let Some((parent_id, table_cell)) = origin_parent(self.state.live_origins[first]) else {
            return Ok(InPlaceRangeOutcome::Fallback);
        };
        for p_idx in (first + 1)..=last {
            let Some((pid, tc)) = origin_parent(self.state.live_origins[p_idx]) else {
                return Ok(InPlaceRangeOutcome::Fallback);
            };
            if pid != parent_id || tc != table_cell {
                return Ok(InPlaceRangeOutcome::Fallback);
            }
        }
        // Check sibling contiguity and absence of inter-paragraph source gaps.
        for p_idx in first..last {
            let a = self.state.live_origins[p_idx];
            let b = self.state.live_origins[p_idx + 1];
            if let (LiveOrigin::Patched { patch_key: ka, .. }, LiveOrigin::Patched { patch_key: kb, .. }) = (a, b)
                && ka == kb
            {
                continue;
            }
            let b_prev = match a {
                LiveOrigin::Base(idx) => idx,
                LiveOrigin::Patched { patch_key, .. } => self.state.structural_patches[&patch_key].base_para_end - 1,
            };
            let b_next = match b {
                LiveOrigin::Base(idx) => idx,
                LiveOrigin::Patched { patch_key, .. } => self.state.structural_patches[&patch_key].base_para_start,
            };
            let mp = &self.state.edit_index.base_paras[b_prev];
            let mn = &self.state.edit_index.base_paras[b_next];
            if mn.child_index != mp.child_index + 1 || mn.gap_before {
                return Ok(InPlaceRangeOutcome::Fallback);
            }
        }

        // Materialize `first` and `last` into `PatchedParagraph` views (O(1 paragraph)).
        let first_pat = match self.state.live_origins[first] {
            LiveOrigin::Base(b) => materialize_base_paragraph(&self.state, &self.doc.paragraphs[first], b, true)?,
            LiveOrigin::Patched { patch_key, slot } => self.state.structural_patches[&patch_key].paragraphs[slot].clone(),
        };
        let last_pat = if last == first {
            first_pat.clone()
        } else {
            match self.state.live_origins[last] {
                LiveOrigin::Base(b) => materialize_base_paragraph(&self.state, &self.doc.paragraphs[last], b, true)?,
                LiveOrigin::Patched { patch_key, slot } => self.state.structural_patches[&patch_key].paragraphs[slot].clone(),
            }
        };

        // Joined text takes another paragraph's look, which the rebuild works out.
        let last_length = self.doc.paragraphs[last].text.len();
        if first != last && lines.len() == 1 && end.offset < last_length && ppr_slice(&first_pat) != ppr_slice(&last_pat) {
            return Ok(InPlaceRangeOutcome::Fallback);
        }

        // Prototype run from `first` (`structure.rs` lines 138-147).
        let mut cursor = 0usize;
        let proto_idx = self.doc.paragraphs[first]
            .runs
            .iter()
            .position(|r| {
                cursor += r.text.len();
                cursor >= start.offset
            })
            .unwrap_or(self.doc.paragraphs[first].runs.len() - 1);
        let proto_run = &first_pat.runs[proto_idx];
        let proto_model = &self.doc.paragraphs[first].runs[proto_idx];
        // If prototype run has no `<w:t>` node (rare authored empty non-text run), fall back.
        if proto_run.t_range.is_none() {
            return Ok(InPlaceRangeOutcome::Fallback);
        }

        let (ordered_ns, namespaces) = ancestor_ns_scope(
            &self.state.edit_index.body_ns,
            first_pat.ancestor_ns.as_deref().map(Vec::as_slice),
            &first_pat.own_ns,
        );

        let prefix = fragment_runs(&first_pat, &self.doc.paragraphs[first], 0, start.offset)?;
        let suffix = fragment_runs(&last_pat, &self.doc.paragraphs[last], end.offset, usize::MAX)?;

        // Check namespace conflict on join (`structure.rs` lines 197-203).
        if first != last
            && lines.len() == 1
            && !suffix.is_empty()
            && last_pat.own_ns.iter().any(|(name, val)| namespaces.get(name) != Some(val))
        {
            return Err(fail("Joining these paragraph namespace scopes is not yet supported."));
        }

        // Locate container block / table cell indices before mutating.
        let (body_block_first, table_cell_loc, table_id) = match table_cell {
            None => {
                let first_id = &self.doc.paragraphs[first].id;
                let Some(b0) = self.doc.blocks.iter().position(|b| matches!(b, Block::Paragraph(id) if id == first_id)) else {
                    return Ok(InPlaceRangeOutcome::Fallback);
                };
                (Some(b0), None, None)
            }
            Some((t_idx, r_idx, c_idx)) => {
                let first_id = &self.doc.paragraphs[first].id;
                let cell = &self.doc.tables[t_idx].rows[r_idx].cells[c_idx];
                let Some(cell_start) = cell.paragraph_ids.iter().position(|id| id == first_id) else {
                    return Ok(InPlaceRangeOutcome::Fallback);
                };
                (None, Some((t_idx, r_idx, c_idx, cell_start)), Some(self.doc.tables[t_idx].id.clone()))
            }
        };

        // Determine enclosing base range `merge_base_start..merge_base_end` and
        // any untouched prefix/suffix paragraphs inside existing patches at the ends.
        let (merge_base_start, prefix_patched, patch_live_start) = match self.state.live_origins[first] {
            LiveOrigin::Base(b) => (b, Vec::new(), first),
            LiveOrigin::Patched { patch_key, slot } => {
                let sp = &self.state.structural_patches[&patch_key];
                (sp.base_para_start, sp.paragraphs[..slot].to_vec(), first - slot)
            }
        };
        let (merge_base_end, suffix_patched, patch_old_live_end) = match self.state.live_origins[last] {
            LiveOrigin::Base(b) => (b + 1, Vec::new(), last + 1),
            LiveOrigin::Patched { patch_key, slot } => {
                let sp = &self.state.structural_patches[&patch_key];
                let tail = sp.paragraphs[slot + 1..].to_vec();
                let tail_len = tail.len();
                (sp.base_para_end, tail, last + 1 + tail_len)
            }
        };

        // If upgrading `all_derived_invalidated` to `All` while an existing structural
        // patch outside `merge_base_start..merge_base_end` still contains `<w:proofErr>`
        // (from an earlier format-only edit), fall back once so `invalidate_docx_derived`
        // strips every `<w:proofErr>` cleanly.
        if self.state.all_derived_invalidated != DerivedInvalidation::All
            && self
                .state
                .structural_patches
                .values()
                .any(|sp| (sp.base_para_end <= merge_base_start || sp.base_para_start >= merge_base_end) && sp.paragraphs.iter().any(|p| p.has_proof_err))
        {
            return Ok(InPlaceRangeOutcome::Fallback);
        }
        // Similarly, if an untouched prefix/suffix sibling inside an overlapped patch still
        // holds `<w:proofErr>`, fall back so it is stripped identically to `replace_docx_range`.
        if self.state.all_derived_invalidated != DerivedInvalidation::All
            && (prefix_patched.iter().any(|p| p.has_proof_err) || suffix_patched.iter().any(|p| p.has_proof_err))
        {
            return Ok(InPlaceRangeOutcome::Fallback);
        }

        // Build all new `PatchedParagraph`s and `Paragraph` models (tentatively advancing `next_id`,
        // rolling it back if `max_entry_bytes` fails!).
        let mut temp_state_next_id = self.state.next_id;
        let first_model = &self.doc.paragraphs[first];
        let last_model = &self.doc.paragraphs[last];
        let resolver = self.state.edit_index.style_resolver.as_ref().expect("checked style_resolver");

        let mut new_patched_paras: Vec<PatchedParagraph> = Vec::with_capacity(lines.len());
        let mut new_models: Vec<Paragraph> = Vec::with_capacity(lines.len());

        // Pre-build runs for each output line before assigning IDs so errors abort cleanly.
        let mut per_line_runs: Vec<Vec<BuiltRun>> = Vec::with_capacity(lines.len());
        let mut prefix_opt = Some(prefix);
        let mut suffix_opt = Some(suffix);
        for (index, line) in lines.iter().enumerate() {
            let last_line = index == lines.len() - 1;
            let length = (if index == 0 { start.offset } else { 0 })
                + line.len()
                + if last_line { last_length - end.offset.min(last_length) } else { 0 };
            let mut runs_for_line = Vec::new();
            if length == 0 {
                runs_for_line.push(build_inserted_run(&first_pat, proto_run, proto_model, "", &ordered_ns, &namespaces)?);
            }
            if index == 0
                && let Some(p) = prefix_opt.take()
            {
                runs_for_line.extend(p);
            }
            if !line.is_empty() {
                runs_for_line.push(build_inserted_run(&first_pat, proto_run, proto_model, line, &ordered_ns, &namespaces)?);
            }
            if last_line
                && let Some(s) = suffix_opt.take()
            {
                runs_for_line.extend(s);
            }
            per_line_runs.push(runs_for_line);
        }

        // Assign paragraph & run IDs in the exact order of `index_docx_identities`.
        let mut fresh_id = |prefix: &str| {
            let id = format!("{prefix}{temp_state_next_id}");
            temp_state_next_id += 1;
            id
        };
        for (index, built_runs) in per_line_runs.into_iter().enumerate() {
            let last_line = index == lines.len() - 1;
            let (owner, owner_model) = if last_line && index > 0 { (&last_pat, last_model) } else { (&first_pat, first_model) };
            let (owner_ordered_ns, owner_ns_map) = ancestor_ns_scope(
                &self.state.edit_index.body_ns,
                owner.ancestor_ns.as_deref().map(Vec::as_slice),
                &owner.own_ns,
            );
            let owner_cell_layers = owner.table_cell.and_then(|tc| self.state.edit_index.cell_style_layers.get(&tc));
            let owner_table_run: Vec<&XmlElement> = owner_cell_layers.map_or(Vec::new(), |(_, r)| r.iter().collect());
            let id = if index == 0 { first_model.id.clone() } else { fresh_id("p~") };
            let mut runs_with_ids = Vec::with_capacity(built_runs.len());
            let opening = para_open_tag(owner, index > 0);
            let ppr = ppr_slice(owner);
            let approx_len = opening.len() + ppr.len() + built_runs.iter().map(|r| r.xml.len()).sum::<usize>() + owner.name.len() + 3;
            let mut xml = String::with_capacity(approx_len);
            xml.push_str(&opening);
            let start_tag_end = xml.len();
            let ppr_range = if ppr.is_empty() {
                None
            } else {
                let s = xml.len();
                xml.push_str(ppr);
                Some((s, xml.len()))
            };
            let mut model_runs = Vec::with_capacity(built_runs.len());
            for mut br in built_runs {
                resolve_built_run(
                    resolver,
                    &owner_table_run,
                    owner_model.style_id.as_deref(),
                    &owner_ordered_ns,
                    &owner_ns_map,
                    &mut br,
                )?;
                let run_id = fresh_id("r~");
                let r_start = xml.len();
                xml.push_str(&br.xml);
                let r_end = xml.len();
                br.model.id = run_id.clone();
                runs_with_ids.push(PatchedRun {
                    id: run_id,
                    start: r_start,
                    end: r_end,
                    start_tag_end: r_start + br.start_tag_end,
                    name: br.name,
                    namespace: br.namespace,
                    rpr_range: br.rpr_range.map(|(a, b)| (r_start + a, r_start + b)),
                    t_range: br.t_range.map(|(a, b, c)| (r_start + a, r_start + b, r_start + c)),
                    t_name: br.t_name,
                    xmlns_names: br.xmlns_names,
                    base_text: br.base_text,
                    base_t_xml: br.base_t_xml,
                    font_rule: br.font_rule,
                });
                model_runs.push(br.model);
            }
            xml.push_str("</");
            xml.push_str(&owner.name);
            xml.push('>');

            let p_text: String = model_runs.iter().map(|r| r.text.as_str()).collect();
            let original_runs = owner_model.original_runs.as_ref().map(|_| {
                model_runs
                    .iter()
                    .map(|r| {
                        let mut o = r.clone();
                        o.can_edit = false;
                        o
                    })
                    .collect()
            });
            let original_text = original_runs.as_ref().map(|_| p_text.clone());
            let mut display = owner_model.display.clone();
            display.drop_before = false;
            display.drop_after = false;
            display.joins_previous = false;
            display.joins_next = false;

            new_models.push(Paragraph {
                id: id.clone(),
                text: p_text,
                style_id: owner_model.style_id.clone(),
                alignment: owner_model.alignment.clone(),
                spacing_before_points: owner_model.spacing_before_points,
                spacing_after_points: owner_model.spacing_after_points,
                line_spacing_multiple: owner_model.line_spacing_multiple,
                list_kind: owner_model.list_kind,
                list_level: owner_model.list_level,
                list_number: owner_model.list_number,
                runs: model_runs,
                original_text,
                original_runs,
                revision_ids: Vec::new(),
                locked: false,
                display,
            });
            new_patched_paras.push(PatchedParagraph {
                id,
                xml,
                name: owner.name.clone(),
                namespace: owner.namespace.clone(),
                start_tag_end,
                ppr_range,
                w14_id_attrs: if index > 0 { Vec::new() } else { owner.w14_id_attrs.clone() },
                own_ns: owner.own_ns.clone(),
                ancestor_ns: owner.ancestor_ns.clone(),
                parent_id: owner.parent_id,
                table_cell: owner.table_cell,
                has_proof_err: false,
                runs: runs_with_ids,
            });
        }

        // Caret position after edit (`structure.rs` lines 216-219).
        let caret_para_id = new_models.last().unwrap().id.clone();
        let caret_offset = (if lines.len() == 1 { start.offset } else { 0 }) + lines[lines.len() - 1].len();
        let pos = TextPosition { paragraph_id: caret_para_id, offset: caret_offset };
        let selection = TextRange { anchor: pos.clone(), focus: pos };

        self.commit_structural_splice(SplicePlan {
            first,
            last,
            body_block_first,
            table_cell_loc,
            table_id,
            merge_base_start,
            merge_base_end,
            patch_live_start,
            patch_old_live_end,
            prefix_patched,
            suffix_patched,
            new_patched_paras,
            new_models,
            next_id: temp_state_next_id,
            target_derived: DerivedInvalidation::All,
            selection,
            size_limit_msg: "Range edit exceeds the document-part size limit.",
        })
    }

    fn locate_single_paragraph_splice(&self, first: usize) -> Option<SingleParaSplice> {
        let table_cell = match self.state.live_origins.get(first).copied()? {
            LiveOrigin::Base(b) => {
                let m = self.state.edit_index.base_paras.get(b)?;
                if !m.can_structural_edit {
                    return None;
                }
                m.table_cell
            }
            LiveOrigin::Patched { patch_key, slot } => {
                let p = self.state.structural_patches.get(&patch_key)?.paragraphs.get(slot)?;
                p.table_cell
            }
        };
        let (body_block_first, table_cell_loc, table_id) = match table_cell {
            None => {
                let first_id = &self.doc.paragraphs[first].id;
                let b0 = self.doc.blocks.iter().position(|b| matches!(b, Block::Paragraph(id) if id == first_id))?;
                (Some(b0), None, None)
            }
            Some((t_idx, r_idx, c_idx)) => {
                let first_id = &self.doc.paragraphs[first].id;
                let cell = &self.doc.tables[t_idx].rows[r_idx].cells[c_idx];
                let cell_start = cell.paragraph_ids.iter().position(|id| id == first_id)?;
                (None, Some((t_idx, r_idx, c_idx, cell_start)), Some(self.doc.tables[t_idx].id.clone()))
            }
        };
        let (merge_base_start, merge_base_end, prefix_patched, suffix_patched, patch_live_start, patch_old_live_end) =
            match self.state.live_origins[first] {
                LiveOrigin::Base(b) => (b, b + 1, Vec::new(), Vec::new(), first, first + 1),
                LiveOrigin::Patched { patch_key, slot } => {
                    let sp = &self.state.structural_patches[&patch_key];
                    let prefix = sp.paragraphs[..slot].to_vec();
                    let tail = sp.paragraphs[slot + 1..].to_vec();
                    let tail_len = tail.len();
                    (sp.base_para_start, sp.base_para_end, prefix, tail, first - slot, first + 1 + tail_len)
                }
            };
        Some(SingleParaSplice {
            body_block_first,
            table_cell_loc,
            table_id,
            merge_base_start,
            merge_base_end,
            patch_live_start,
            patch_old_live_end,
            prefix_patched,
            suffix_patched,
            table_cell,
        })
    }

    fn noop_revision_patch(&mut self, first: usize, selection: TextRange) -> InPlaceRangeOutcome {
        let prev_revision = self.doc.revision;
        self.doc.revision = prev_revision + 1;
        let inverse = DocxRangeDelta {
            first,
            current_count: 0,
            restore_paragraphs: Vec::new(),
            body_block_first: None,
            table_cell_loc: None,
            patch_live_start: 0,
            patch_current_live_count: 0,
            merge_base_start: 0,
            merge_base_end: 0,
            restore_patches: Vec::new(),
            restore_pending_edits: Vec::new(),
            restore_pending_invalidated: Vec::new(),
            restore_prev_neighbor: None,
            restore_next_neighbor: None,
            restore_all_derived_invalidated: self.state.all_derived_invalidated,
            restore_materialized_len: self.state.materialized_len,
            restore_next_id: self.state.next_id,
            restore_revision: prev_revision,
            noop_revision_only: true,
        };
        InPlaceRangeOutcome::Applied(Box::new(DocxRangePatch {
            inverse,
            selection,
            first,
            old_count: 0,
            new_count: 0,
            body_block_first: None,
            table_id: None,
            removed_ids: Vec::new(),
            inserted_ids: Vec::new(),
            changed_neighbors: Vec::new(),
            word_delta: 0,
            utf16_delta: 0,
        }))
    }

    /// Attempt a single-paragraph formatting operation (`FormatRun`, `FormatParagraph`,
    /// or `FormatRange`) incrementally in place, producing a compact reversible
    /// `DocxRangeDelta` instead of cloning the full document.
    pub fn apply_format_in_place(&mut self, operation: &Operation) -> Result<InPlaceRangeOutcome> {
        if !self.doc.can_edit {
            return Err(invalid("read-only", "This package cannot be safely edited by the current engine."));
        }
        if self.state.live_origins.len() != self.doc.paragraphs.len() {
            return Ok(InPlaceRangeOutcome::Fallback);
        }
        let Some(resolver) = self.state.edit_index.style_resolver.clone() else {
            return Ok(InPlaceRangeOutcome::Fallback);
        };
        let Some(lists) = self.state.edit_index.list_display.clone() else {
            return Ok(InPlaceRangeOutcome::Fallback);
        };

        match operation {
            Operation::FormatRun { run_id, style } => {
                // Locate owning paragraph & run index (O(1) via edit_index / patched_run_locs, fallback scan).
                let (first, run_idx) = if let Some(&(patch_key, slot, r_idx)) = self.state.patched_run_locs.get(run_id) {
                    let Some(pat_para) = self.state.structural_patches.get(&patch_key).and_then(|sp| sp.paragraphs.get(slot)) else {
                        return Ok(InPlaceRangeOutcome::Fallback);
                    };
                    let Some(p_idx) = self.doc.paragraphs.iter().position(|p| p.id == pat_para.id) else {
                        return Ok(InPlaceRangeOutcome::Fallback);
                    };
                    (p_idx, r_idx)
                } else if let Some(node) = self.state.edit_index.run_nodes.get(run_id)
                    && !self.state.is_base_para_patched(node.base_para_idx)
                {
                    let Some(p_idx) = self
                        .doc
                        .paragraphs
                        .get(node.base_para_idx)
                        .filter(|p| p.id == node.paragraph_id)
                        .map(|_| node.base_para_idx)
                        .or_else(|| self.doc.paragraphs.iter().position(|p| p.id == node.paragraph_id))
                    else {
                        return Ok(InPlaceRangeOutcome::Fallback);
                    };
                    (p_idx, node.run_index)
                } else {
                    let Some((p_idx, r_idx)) = self.doc.paragraphs.iter().enumerate().find_map(|(pi, p)| {
                        p.runs.iter().position(|r| &r.id == run_id).map(|ri| (pi, ri))
                    }) else {
                        return Ok(InPlaceRangeOutcome::Fallback);
                    };
                    (p_idx, r_idx)
                };

                if !self.doc.paragraphs[first].revision_ids.is_empty() {
                    return Ok(InPlaceRangeOutcome::Fallback);
                }
                let Some(loc) = self.locate_single_paragraph_splice(first) else {
                    return Ok(InPlaceRangeOutcome::Fallback);
                };

                let strip_proof = match self.state.live_origins[first] {
                    LiveOrigin::Base(b) => {
                        self.state.all_derived_invalidated == DerivedInvalidation::All || self.state.pending_invalidated.contains(&b)
                    }
                    LiveOrigin::Patched { .. } => false,
                };
                let pat = match self.state.live_origins[first] {
                    LiveOrigin::Base(b) => materialize_base_paragraph(&self.state, &self.doc.paragraphs[first], b, strip_proof)?,
                    LiveOrigin::Patched { patch_key, slot } => self.state.structural_patches[&patch_key].paragraphs[slot].clone(),
                };
                if pat.runs.len() != self.doc.paragraphs[first].runs.len() || run_idx >= pat.runs.len() {
                    return Ok(InPlaceRangeOutcome::Fallback);
                }

                let (ordered_ns, ns_map) = ancestor_ns_scope(
                    &self.state.edit_index.body_ns,
                    pat.ancestor_ns.as_deref().map(Vec::as_slice),
                    &pat.own_ns,
                );
                let target_run = &pat.runs[run_idx];
                let run_xml = &pat.xml[target_run.start..target_run.end];
                let (wrapped, shift) = wrap_with_ns(&ordered_ns, &ns_map, run_xml)?;
                let parsed_root = parse_xml(&wrapped)?;
                let run_el = parsed_root.children.first().ok_or_else(|| invalid("invalid-edit", "Failed to parse run fragment."))?;
                let patch = format_run_patch(&wrapped, run_el, style)?;
                let local_start = target_run.start + (patch.start - shift);
                let local_end = target_run.start + (patch.end - shift);
                let mut new_xml = String::with_capacity(pat.xml.len() + patch.text.len());
                new_xml.push_str(&pat.xml[..local_start]);
                new_xml.push_str(&patch.text);
                new_xml.push_str(&pat.xml[local_end..]);

                let pos = TextPosition { paragraph_id: self.doc.paragraphs[first].id.clone(), offset: 0 };
                let selection = TextRange { anchor: pos.clone(), focus: pos };
                if new_xml == pat.xml {
                    return Ok(self.noop_revision_patch(first, selection));
                }

                let old_model = &self.doc.paragraphs[first];
                let run_ids: Vec<String> = pat.runs.iter().map(|r| r.id.clone()).collect();
                let mut font_rules: Vec<Option<RunFontRule>> = pat.runs.iter().map(|r| r.font_rule.clone()).collect();
                let (mut new_pat, new_p_el, _) = parse_patched_paragraph_xml(
                    new_xml,
                    pat.id.clone(),
                    &run_ids,
                    &font_rules,
                    pat.ancestor_ns.clone(),
                    pat.parent_id,
                    pat.table_cell,
                    &self.state.edit_index.body_ns,
                )?;
                let cell_layers = loc.table_cell.and_then(|tc| self.state.edit_index.cell_style_layers.get(&tc));
                let table_run: Vec<&XmlElement> = cell_layers.map_or(Vec::new(), |(_, r)| r.iter().collect());
                let new_xml_runs: Vec<&XmlElement> = new_p_el.children.iter().filter(|n| is_word(n, "r")).collect();
                if new_xml_runs.len() != old_model.runs.len() {
                    return Ok(InPlaceRangeOutcome::Fallback);
                }
                let rpr_props = word_child(Some(new_xml_runs[run_idx]), "rPr");
                let mut new_model = old_model.clone();
                let (r_style, resolved, font_rule, r_display) = resolve_run_look(
                    &resolver,
                    &table_run,
                    new_model.style_id.as_deref(),
                    rpr_props,
                    &new_model.runs[run_idx].text,
                    new_model.runs[run_idx].display.note_mark.clone(),
                );
                new_model.runs[run_idx].style = r_style;
                new_model.runs[run_idx].resolved_style = Some(resolved);
                new_model.runs[run_idx].display = r_display;
                if let Some(orig) = &mut new_model.original_runs
                    && let Some(orig_r) = orig.get_mut(run_idx)
                {
                    orig_r.style = new_model.runs[run_idx].style.clone();
                    orig_r.resolved_style = new_model.runs[run_idx].resolved_style.clone();
                    orig_r.display = new_model.runs[run_idx].display.clone();
                }
                font_rules[run_idx] = font_rule;
                new_pat.runs[run_idx].font_rule = font_rules[run_idx].clone();

                self.commit_structural_splice(SplicePlan {
                    first,
                    last: first,
                    body_block_first: loc.body_block_first,
                    table_cell_loc: loc.table_cell_loc,
                    table_id: loc.table_id,
                    merge_base_start: loc.merge_base_start,
                    merge_base_end: loc.merge_base_end,
                    patch_live_start: loc.patch_live_start,
                    patch_old_live_end: loc.patch_old_live_end,
                    prefix_patched: loc.prefix_patched,
                    suffix_patched: loc.suffix_patched,
                    new_patched_paras: vec![new_pat],
                    new_models: vec![new_model],
                    next_id: self.state.next_id,
                    target_derived: DerivedInvalidation::LayoutOnly,
                    selection,
                    size_limit_msg: "Document edits exceed the part size limit.",
                })
            }

            Operation::FormatRange { paragraph_id, start, end, style } => {
                let Some(first) = self.doc.paragraphs.iter().position(|p| p.id == *paragraph_id) else {
                    return Ok(InPlaceRangeOutcome::Fallback);
                };
                if !self.doc.paragraphs[first].revision_ids.is_empty() {
                    return Ok(InPlaceRangeOutcome::Fallback);
                }
                let p_text = &self.doc.paragraphs[first].text;
                if *end <= *start || *end > p_text.len() {
                    return Err(invalid("invalid-range", "Select a nonempty text range inside one paragraph."));
                }
                if !p_text.is_char_boundary(*start) || !p_text.is_char_boundary(*end) {
                    return Err(invalid("invalid-range", "Selection cannot split a Unicode character."));
                }
                let Some(loc) = self.locate_single_paragraph_splice(first) else {
                    return Ok(InPlaceRangeOutcome::Fallback);
                };

                let strip_proof = match self.state.live_origins[first] {
                    LiveOrigin::Base(b) => {
                        self.state.all_derived_invalidated == DerivedInvalidation::All || self.state.pending_invalidated.contains(&b)
                    }
                    LiveOrigin::Patched { .. } => false,
                };
                let pat = match self.state.live_origins[first] {
                    LiveOrigin::Base(b) => materialize_base_paragraph(&self.state, &self.doc.paragraphs[first], b, strip_proof)?,
                    LiveOrigin::Patched { patch_key, slot } => self.state.structural_patches[&patch_key].paragraphs[slot].clone(),
                };
                let old_model = &self.doc.paragraphs[first];
                if pat.runs.len() != old_model.runs.len() {
                    return Ok(InPlaceRangeOutcome::Fallback);
                }

                // Identify overlapping runs and check they are plain editable text runs.
                let mut cursor = 0usize;
                let mut overlaps: Vec<(usize, usize, usize)> = Vec::new();
                for (r_idx, run) in old_model.runs.iter().enumerate() {
                    let local_start = start.saturating_sub(cursor);
                    let local_end = run.text.len().min(end.saturating_sub(cursor));
                    if local_start < local_end {
                        if pat.runs[r_idx].t_range.is_none() {
                            return Ok(InPlaceRangeOutcome::Fallback);
                        }
                        overlaps.push((r_idx, local_start, local_end));
                    }
                    cursor += run.text.len();
                }
                if overlaps.is_empty() {
                    return Ok(InPlaceRangeOutcome::Fallback);
                }

                let (ordered_ns, ns_map) = ancestor_ns_scope(
                    &self.state.edit_index.body_ns,
                    pat.ancestor_ns.as_deref().map(Vec::as_slice),
                    &pat.own_ns,
                );
                // Assign fresh IDs in the exact order of `format_docx_text_range`:
                // In reverse order of overlapping runs, each iteration allocates `middle`
                // (when `a > 0`) via `ensure_identity`, then `apply_docx_xml_operation` ->
                // `patch_docx_source` -> `index_docx_identities` immediately allocates
                // `suffix` (when `b < run.len()`).
                let mut temp_next_id = self.state.next_id;
                let mut fresh_r = || {
                    let id = format!("r~{temp_next_id}");
                    temp_next_id += 1;
                    id
                };
                let mut middle_ids: HashMap<usize, String> = HashMap::new();
                let mut suffix_ids: HashMap<usize, String> = HashMap::new();
                for &(r_idx, a, b) in overlaps.iter().rev() {
                    if a > 0 {
                        middle_ids.insert(r_idx, fresh_r());
                    } else {
                        middle_ids.insert(r_idx, old_model.runs[r_idx].id.clone());
                    }
                    if b < old_model.runs[r_idx].text.len() {
                        suffix_ids.insert(r_idx, fresh_r());
                    }
                }

                // Build replacement fragments for each overlapping run.
                let mut replacement_by_run: HashMap<usize, (String, Vec<String>)> = HashMap::new();
                for &(r_idx, a, b) in &overlaps {
                    let pr = &pat.runs[r_idx];
                    let mr = &old_model.runs[r_idx];
                    let mut pieces_xml = String::new();
                    let mut pieces_ids = Vec::new();
                    if a > 0 {
                        let pre = build_sliced_run(&pat, pr, mr, &mr.text[..a])?;
                        pieces_xml.push_str(&pre.xml);
                        pieces_ids.push(mr.id.clone());
                    }
                    let mid = build_sliced_run(&pat, pr, mr, &mr.text[a..b])?;
                    let (wrapped, shift) = wrap_with_ns(&ordered_ns, &ns_map, &mid.xml)?;
                    let parsed_root = parse_xml(&wrapped)?;
                    let run_el = parsed_root.children.first().ok_or_else(|| invalid("invalid-edit", "Failed to parse run fragment."))?;
                    let r_patch = format_run_patch(&wrapped, run_el, style)?;
                    let ls = r_patch.start - shift;
                    let le = r_patch.end - shift;
                    pieces_xml.push_str(&mid.xml[..ls]);
                    pieces_xml.push_str(&r_patch.text);
                    pieces_xml.push_str(&mid.xml[le..]);
                    pieces_ids.push(middle_ids[&r_idx].clone());
                    if b < mr.text.len() {
                        let suf = build_sliced_run(&pat, pr, mr, &mr.text[b..])?;
                        pieces_xml.push_str(&suf.xml);
                        pieces_ids.push(suffix_ids[&r_idx].clone());
                    }
                    replacement_by_run.insert(r_idx, (pieces_xml, pieces_ids));
                }

                // Splice replacement fragments into `pat.xml` preserving any untouched runs and `<w:proofErr>`.
                let mut new_xml = String::with_capacity(pat.xml.len() + 256);
                let mut new_run_ids = Vec::with_capacity(old_model.runs.len() + overlaps.len() * 2);
                let mut xml_cursor = 0usize;
                for (r_idx, pr) in pat.runs.iter().enumerate() {
                    new_xml.push_str(&pat.xml[xml_cursor..pr.start]);
                    if let Some((rep_xml, ids)) = replacement_by_run.get(&r_idx) {
                        new_xml.push_str(rep_xml);
                        new_run_ids.extend(ids.iter().cloned());
                    } else {
                        new_xml.push_str(&pat.xml[pr.start..pr.end]);
                        new_run_ids.push(pr.id.clone());
                    }
                    xml_cursor = pr.end;
                }
                new_xml.push_str(&pat.xml[xml_cursor..]);

                let pos = TextPosition { paragraph_id: old_model.id.clone(), offset: *end };
                let selection = TextRange { anchor: pos.clone(), focus: pos };
                if new_xml == pat.xml {
                    return Ok(self.noop_revision_patch(first, selection));
                }

                let empty_rules: Vec<Option<RunFontRule>> = vec![None; new_run_ids.len()];
                let (mut new_pat, new_p_el, _) = parse_patched_paragraph_xml(
                    new_xml,
                    pat.id.clone(),
                    &new_run_ids,
                    &empty_rules,
                    pat.ancestor_ns.clone(),
                    pat.parent_id,
                    pat.table_cell,
                    &self.state.edit_index.body_ns,
                )?;
                let new_xml_runs: Vec<&XmlElement> = new_p_el.children.iter().filter(|n| is_word(n, "r")).collect();
                if new_xml_runs.len() != new_run_ids.len() {
                    return Ok(InPlaceRangeOutcome::Fallback);
                }

                let cell_layers = loc.table_cell.and_then(|tc| self.state.edit_index.cell_style_layers.get(&tc));
                let table_run: Vec<&XmlElement> = cell_layers.map_or(Vec::new(), |(_, r)| r.iter().collect());
                let mut new_runs = Vec::with_capacity(new_xml_runs.len());
                for (i, r_el) in new_xml_runs.iter().enumerate() {
                    let r_text = new_pat.runs[i].base_text.clone();
                    let rpr_props = word_child(Some(r_el), "rPr");
                    let (r_style, resolved, font_rule, r_display) =
                        resolve_run_look(&resolver, &table_run, old_model.style_id.as_deref(), rpr_props, &r_text, None);
                    new_pat.runs[i].font_rule = font_rule;
                    new_runs.push(Run {
                        id: new_run_ids[i].clone(),
                        text: r_text,
                        style: r_style,
                        resolved_style: Some(resolved),
                        can_edit: new_pat.runs[i].t_range.is_some(),
                        hyperlink_id: None,
                        target: None,
                        page_breaks: Vec::new(),
                        display: r_display,
                    });
                }
                let mut new_model = old_model.clone();
                new_model.original_runs = old_model.original_runs.as_ref().map(|_| {
                    new_runs
                        .iter()
                        .map(|r| {
                            let mut o = r.clone();
                            o.can_edit = false;
                            o
                        })
                        .collect()
                });
                new_model.runs = new_runs;

                self.commit_structural_splice(SplicePlan {
                    first,
                    last: first,
                    body_block_first: loc.body_block_first,
                    table_cell_loc: loc.table_cell_loc,
                    table_id: loc.table_id,
                    merge_base_start: loc.merge_base_start,
                    merge_base_end: loc.merge_base_end,
                    patch_live_start: loc.patch_live_start,
                    patch_old_live_end: loc.patch_old_live_end,
                    prefix_patched: loc.prefix_patched,
                    suffix_patched: loc.suffix_patched,
                    new_patched_paras: vec![new_pat],
                    new_models: vec![new_model],
                    next_id: temp_next_id,
                    target_derived: DerivedInvalidation::LayoutOnly,
                    selection,
                    size_limit_msg: "Document edits exceed the part size limit.",
                })
            }

            Operation::FormatParagraph { paragraph_id, format } => {
                let Some(first) = self.doc.paragraphs.iter().position(|p| p.id == *paragraph_id) else {
                    return Ok(InPlaceRangeOutcome::Fallback);
                };
                if let Some(Some(style_id)) = &format.style_id {
                    // If `styles.xml` doesn't already define this style, fall back so
                    // `ensure_docx_named_style` can add a builtin or report the canonical error.
                    if !resolver.has_paragraph_style(style_id) {
                        return Ok(InPlaceRangeOutcome::Fallback);
                    }
                }
                if format.style_id.is_some() {
                    let old_p = &self.doc.paragraphs[first];
                    // Changing style on or to a numbered/list paragraph can alter list counters.
                    if old_p.list_kind.is_some() || old_p.list_number.is_some() || old_p.display.marker.is_some() {
                        return Ok(InPlaceRangeOutcome::Fallback);
                    }
                    let new_style = format.style_id.as_ref().and_then(|s| s.as_deref());
                    let new_chain = resolver.style_chain("paragraph", new_style.or(resolver.default_paragraph_id()));
                    if display::paragraph_numbering(None, &new_chain).is_some() {
                        return Ok(InPlaceRangeOutcome::Fallback);
                    }
                }

                let Some(loc) = self.locate_single_paragraph_splice(first) else {
                    return Ok(InPlaceRangeOutcome::Fallback);
                };

                let strip_proof = match self.state.live_origins[first] {
                    LiveOrigin::Base(b) => {
                        self.state.all_derived_invalidated == DerivedInvalidation::All || self.state.pending_invalidated.contains(&b)
                    }
                    LiveOrigin::Patched { .. } => false,
                };
                let pat = match self.state.live_origins[first] {
                    LiveOrigin::Base(b) => materialize_base_paragraph(&self.state, &self.doc.paragraphs[first], b, strip_proof)?,
                    LiveOrigin::Patched { patch_key, slot } => self.state.structural_patches[&patch_key].paragraphs[slot].clone(),
                };
                let old_model = &self.doc.paragraphs[first];
                let (ordered_anc, anc_map) = ancestor_ns_scope(
                    &self.state.edit_index.body_ns,
                    pat.ancestor_ns.as_deref().map(Vec::as_slice),
                    &[],
                );
                let (wrapped, shift) = wrap_with_ns(&ordered_anc, &anc_map, &pat.xml)?;
                let parsed_root = parse_xml(&wrapped)?;
                let p_el = parsed_root.children.first().ok_or_else(|| invalid("invalid-edit", "Failed to parse paragraph fragment."))?;
                let patch = format_paragraph_patch(&wrapped, p_el, format)?;
                let local_start = patch.start - shift;
                let local_end = patch.end - shift;
                let mut new_xml = String::with_capacity(pat.xml.len() + patch.text.len());
                new_xml.push_str(&pat.xml[..local_start]);
                new_xml.push_str(&patch.text);
                new_xml.push_str(&pat.xml[local_end..]);

                let pos = TextPosition { paragraph_id: old_model.id.clone(), offset: 0 };
                let selection = TextRange { anchor: pos.clone(), focus: pos };
                if new_xml == pat.xml {
                    return Ok(self.noop_revision_patch(first, selection));
                }

                let run_ids: Vec<String> = pat.runs.iter().map(|r| r.id.clone()).collect();
                let font_rules: Vec<Option<RunFontRule>> = pat.runs.iter().map(|r| r.font_rule.clone()).collect();
                let (mut new_pat, new_p_el, _) = parse_patched_paragraph_xml(
                    new_xml,
                    pat.id.clone(),
                    &run_ids,
                    &font_rules,
                    pat.ancestor_ns.clone(),
                    pat.parent_id,
                    pat.table_cell,
                    &self.state.edit_index.body_ns,
                )?;
                let ppr = word_child(Some(&new_p_el), "pPr");
                let style_id = val(word_child(ppr, "pStyle")).map(str::to_string);
                let cell_layers = loc.table_cell.and_then(|tc| self.state.edit_index.cell_style_layers.get(&tc));
                let table_paragraph: Vec<&XmlElement> = cell_layers.map_or(Vec::new(), |(p, _)| p.iter().collect());
                let table_run: Vec<&XmlElement> = cell_layers.map_or(Vec::new(), |(_, r)| r.iter().collect());
                let inherited = if loc.table_cell.is_some() {
                    resolver.paragraph_in_table(style_id.as_deref(), &table_paragraph)
                } else {
                    resolver.paragraph(style_id.as_deref())
                };
                let spacing = word_child(ppr, "spacing");
                let spacing_number = |name: &str, divisor: f64| {
                    own(spacing, name).filter(|t| digits(t)).and_then(|t| t.parse::<f64>().ok()).map(|v| v / divisor)
                };
                let rule = own(spacing, "lineRule");
                let style_chain = resolver.style_chain("paragraph", style_id.as_deref().or(resolver.default_paragraph_id()));
                let list = display::paragraph_numbering(ppr, &style_chain);
                let mut display_layers = resolver.paragraph_layers(style_id.as_deref(), &table_paragraph);
                if let Some(properties) = list.as_ref().and_then(|(num, level)| lists.level(num, *level)).and_then(|l| l.properties.as_ref()) {
                    display_layers.push(properties);
                }
                display_layers.extend(ppr);
                let mut paragraph_display = display::paragraph_display(&display_layers, resolver.theme());
                paragraph_display.marker = old_model.display.marker.clone();

                let mut new_model = old_model.clone();
                new_model.style_id = style_id.clone();
                new_model.alignment = val(word_child(ppr, "jc")).map(str::to_string).or(inherited.alignment.flatten());
                new_model.spacing_before_points = spacing_number("before", 20.0).or(inherited.spacing_before_points.flatten());
                new_model.spacing_after_points = spacing_number("after", 20.0).or(inherited.spacing_after_points.flatten());
                new_model.line_spacing_multiple = if spacing.is_none() || rule.is_none() || rule == Some("auto") {
                    spacing_number("line", 240.0).or(inherited.line_spacing_multiple.flatten())
                } else {
                    None
                };
                new_model.display = paragraph_display;

                // If `style_id` changed, re-resolve every run's inherited look against the new paragraph style.
                if format.style_id.is_some() {
                    let new_xml_runs: Vec<&XmlElement> = new_p_el.children.iter().filter(|n| is_word(n, "r")).collect();
                    if new_xml_runs.len() != new_model.runs.len() {
                        return Ok(InPlaceRangeOutcome::Fallback);
                    }
                    for (i, r_el) in new_xml_runs.iter().enumerate() {
                        let rpr_props = word_child(Some(r_el), "rPr");
                        let (r_style, resolved, font_rule, r_display) = resolve_run_look(
                            &resolver,
                            &table_run,
                            style_id.as_deref(),
                            rpr_props,
                            &new_model.runs[i].text,
                            new_model.runs[i].display.note_mark.clone(),
                        );
                        new_model.runs[i].style = r_style;
                        new_model.runs[i].resolved_style = Some(resolved);
                        new_model.runs[i].display = r_display;
                        if let Some(orig) = &mut new_model.original_runs
                            && let Some(orig_r) = orig.get_mut(i)
                        {
                            orig_r.style = new_model.runs[i].style.clone();
                            orig_r.resolved_style = new_model.runs[i].resolved_style.clone();
                            orig_r.display = new_model.runs[i].display.clone();
                        }
                        new_pat.runs[i].font_rule = font_rule;
                    }
                }

                self.commit_structural_splice(SplicePlan {
                    first,
                    last: first,
                    body_block_first: loc.body_block_first,
                    table_cell_loc: loc.table_cell_loc,
                    table_id: loc.table_id,
                    merge_base_start: loc.merge_base_start,
                    merge_base_end: loc.merge_base_end,
                    patch_live_start: loc.patch_live_start,
                    patch_old_live_end: loc.patch_old_live_end,
                    prefix_patched: loc.prefix_patched,
                    suffix_patched: loc.suffix_patched,
                    new_patched_paras: vec![new_pat],
                    new_models: vec![new_model],
                    next_id: self.state.next_id,
                    target_derived: DerivedInvalidation::LayoutOnly,
                    selection,
                    size_limit_msg: "Document edits exceed the part size limit.",
                })
            }

            _ => Ok(InPlaceRangeOutcome::Fallback),
        }
    }

    fn commit_structural_splice(&mut self, plan: SplicePlan) -> Result<InPlaceRangeOutcome> {
        let SplicePlan {
            first,
            last,
            body_block_first,
            table_cell_loc,
            table_id,
            merge_base_start,
            merge_base_end,
            patch_live_start,
            patch_old_live_end,
            prefix_patched,
            suffix_patched,
            new_patched_paras,
            new_models,
            next_id,
            target_derived,
            selection,
            size_limit_msg,
        } = plan;
        let old_count = last + 1 - first;

        // Build merged `StructuralPatch`.
        let mut merged_paras = Vec::with_capacity(prefix_patched.len() + new_patched_paras.len() + suffix_patched.len());
        merged_paras.extend(prefix_patched);
        merged_paras.extend(new_patched_paras);
        merged_paras.extend(suffix_patched);
        let merged_xml_len: usize = merged_paras.iter().map(|p| p.xml.len()).sum();
        let merged_base_start = self.state.edit_index.base_paras[merge_base_start].start;
        let merged_base_end = self.state.edit_index.base_paras[merge_base_end - 1].end;

        // Compute exact next `materialized_len` and validate against `max_entry_bytes` before mutating.
        let old_region_len = self.state.region_materialized_len(merge_base_start, merge_base_end);
        let mut next_mat_len = self.state.materialized_len as isize - old_region_len as isize + merged_xml_len as isize;
        let prev_all_derived = self.state.all_derived_invalidated;
        let next_all_derived = prev_all_derived.max(target_derived);
        if next_all_derived > prev_all_derived {
            next_mat_len += self.state.unaccounted_derived_len_delta(
                prev_all_derived,
                next_all_derived,
                merge_base_start..merge_base_end,
            );
        }
        if next_mat_len < 0 || (next_mat_len as usize) > self.state.limits.max_entry_bytes {
            return Err(invalid("edit-limit", size_limit_msg));
        }

        // ---- Commit in place (infallible from here on) ----
        let prev_materialized_len = self.state.materialized_len;
        let prev_next_id = self.state.next_id;
        let prev_revision = self.doc.revision;
        let new_count = new_models.len();
        let inserted_ids: Vec<String> = new_models.iter().map(|p| p.id.clone()).collect();
        let removed_ids: Vec<String> = self.doc.paragraphs[first..=last].iter().map(|p| p.id.clone()).collect();

        // 1. Update `state.structural_patches`, `patched_run_locs`, `pending_edits`, `pending_invalidated`.
        let old_patch_keys: Vec<usize> = self.state.structural_patches.range(merge_base_start..merge_base_end).map(|(&k, _)| k).collect();
        let mut restore_patches = Vec::with_capacity(old_patch_keys.len());
        for k in old_patch_keys {
            if let Some(sp) = self.state.structural_patches.remove(&k) {
                remove_patch_run_locs(&mut self.state.patched_run_locs, &sp);
                restore_patches.push((k, sp));
            }
        }
        let merged_patch = StructuralPatch {
            base_para_start: merge_base_start,
            base_para_end: merge_base_end,
            base_start: merged_base_start,
            base_end: merged_base_end,
            paragraphs: merged_paras,
            xml_len: merged_xml_len,
        };
        let patch_new_live_count = merged_patch.paragraphs.len();
        insert_patch_run_locs(&mut self.state.patched_run_locs, merge_base_start, &merged_patch);
        self.state.structural_patches.insert(merge_base_start, merged_patch);

        let moved_pending_keys: Vec<String> = self
            .state
            .pending_edits
            .iter()
            .filter(|(_, pe)| pe.start >= merged_base_start && pe.end <= merged_base_end)
            .map(|(k, _)| k.clone())
            .collect();
        let mut restore_pending_edits = Vec::with_capacity(moved_pending_keys.len());
        for k in moved_pending_keys {
            if let Some(pe) = self.state.pending_edits.remove(&k) {
                restore_pending_edits.push((k, pe));
            }
        }
        let moved_invalidated: Vec<usize> = self.state.pending_invalidated.range(merge_base_start..merge_base_end).copied().collect();
        for &b in &moved_invalidated {
            self.state.pending_invalidated.remove(&b);
        }

        // Update `live_origins` across the whole merged patch span.
        let new_origins = rebuild_origins_for_base_range(merge_base_start, merge_base_end, &self.state.structural_patches);
        debug_assert_eq!(new_origins.len(), patch_new_live_count);
        self.state.live_origins.splice(patch_live_start..patch_old_live_end, new_origins);

        self.state.all_derived_invalidated = next_all_derived;
        self.state.materialized_len = next_mat_len as usize;
        self.state.next_id = next_id;

        // 2. Update `doc.text`, `doc.original_text`, `doc.paragraphs`, `doc.blocks`/`doc.tables`, `doc.pages.sections`.
        let (word_delta, utf16_delta) = splice_doc_text(&mut self.doc, first, old_count, &new_models);
        let restore_paragraphs: Vec<Paragraph> = self.doc.paragraphs.splice(first..=last, new_models).collect();

        let delta_count = new_count as isize - old_count as isize;
        if let Some(b0) = body_block_first {
            self.doc.blocks.splice(b0..b0 + old_count, inserted_ids.iter().map(|id| Block::Paragraph(id.clone())));
            shift_sections(&mut self.doc.pages, b0, delta_count);
        } else if let Some((t_idx, r_idx, c_idx, cell_start)) = table_cell_loc {
            self.doc.tables[t_idx].rows[r_idx].cells[c_idx]
                .paragraph_ids
                .splice(cell_start..cell_start + old_count, inserted_ids.iter().cloned());
        }

        // 3. Recompute neighbor display flags (`join_neighbors`).
        let (restore_prev_neighbor, restore_next_neighbor, changed_neighbors) =
            recompute_local_neighbors(&mut self.doc, first, new_count, body_block_first, table_cell_loc);

        self.doc.revision = prev_revision + 1;
        self.doc.modified = self.state.modified();

        let inverse = DocxRangeDelta {
            first,
            current_count: new_count,
            restore_paragraphs,
            body_block_first,
            table_cell_loc,
            patch_live_start,
            patch_current_live_count: patch_new_live_count,
            merge_base_start,
            merge_base_end,
            restore_patches,
            restore_pending_edits,
            restore_pending_invalidated: moved_invalidated,
            restore_prev_neighbor,
            restore_next_neighbor,
            restore_all_derived_invalidated: prev_all_derived,
            restore_materialized_len: prev_materialized_len,
            restore_next_id: prev_next_id,
            restore_revision: prev_revision,
            noop_revision_only: false,
        };

        Ok(InPlaceRangeOutcome::Applied(Box::new(DocxRangePatch {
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
        })))
    }

    /// Reverse a `DocxRangeDelta` in place during undo or redo, returning the
    /// symmetric delta that replays it in the opposite direction. On error,
    /// the original `delta` is returned unconsumed so the caller never drops
    /// a history entry.
    pub fn restore_range_in_place(
        &mut self,
        delta: DocxRangeDelta,
    ) -> std::result::Result<DocxRangePatch, Box<(DocxRangeDelta, OfficeError)>> {
        if delta.noop_revision_only {
            let prev_revision = self.doc.revision;
            self.doc.revision = delta.restore_revision;
            let first = delta.first;
            let pos = TextPosition {
                paragraph_id: self.doc.paragraphs.get(first).map(|p| p.id.clone()).unwrap_or_default(),
                offset: 0,
            };
            let inverse = DocxRangeDelta { restore_revision: prev_revision, ..delta };
            return Ok(DocxRangePatch {
                inverse,
                selection: TextRange { anchor: pos.clone(), focus: pos },
                first,
                old_count: 0,
                new_count: 0,
                body_block_first: None,
                table_id: None,
                removed_ids: Vec::new(),
                inserted_ids: Vec::new(),
                changed_neighbors: Vec::new(),
                word_delta: 0,
                utf16_delta: 0,
            });
        }
        let first = delta.first;
        let old_count = delta.current_count;
        let new_count = delta.restore_paragraphs.len();
        if first + old_count > self.doc.paragraphs.len()
            || delta.patch_live_start + delta.patch_current_live_count > self.state.live_origins.len()
            || delta.merge_base_start >= delta.merge_base_end
            || delta.merge_base_end > self.state.edit_index.base_paras.len()
        {
            return Err(Box::new((
                delta,
                invalid("invalid-edit", "Structural history delta does not match the current document."),
            )));
        }

        let prev_all_derived = self.state.all_derived_invalidated;
        let prev_materialized_len = self.state.materialized_len;
        let prev_next_id = self.state.next_id;
        let prev_revision = self.doc.revision;

        // 1. Swap `structural_patches` in `merge_base_start..merge_base_end`.
        let cur_keys: Vec<usize> = self
            .state
            .structural_patches
            .range(delta.merge_base_start..delta.merge_base_end)
            .map(|(&k, _)| k)
            .collect();
        let mut inverse_patches = Vec::with_capacity(cur_keys.len());
        for k in cur_keys {
            if let Some(sp) = self.state.structural_patches.remove(&k) {
                remove_patch_run_locs(&mut self.state.patched_run_locs, &sp);
                inverse_patches.push((k, sp));
            }
        }
        for (k, sp) in delta.restore_patches {
            insert_patch_run_locs(&mut self.state.patched_run_locs, k, &sp);
            self.state.structural_patches.insert(k, sp);
        }

        // Swap `pending_edits` in `merged_base_start..merged_base_end`.
        let merged_base_start = self.state.edit_index.base_paras[delta.merge_base_start].start;
        let merged_base_end = self.state.edit_index.base_paras[delta.merge_base_end - 1].end;
        let cur_pending_keys: Vec<String> = self
            .state
            .pending_edits
            .iter()
            .filter(|(_, pe)| pe.start >= merged_base_start && pe.end <= merged_base_end)
            .map(|(k, _)| k.clone())
            .collect();
        let mut inverse_pending_edits = Vec::with_capacity(cur_pending_keys.len());
        for k in cur_pending_keys {
            if let Some(pe) = self.state.pending_edits.remove(&k) {
                inverse_pending_edits.push((k, pe));
            }
        }
        for (k, pe) in delta.restore_pending_edits {
            self.state.pending_edits.insert(k, pe);
        }

        // Swap `pending_invalidated` in `merge_base_start..merge_base_end`.
        let cur_invalidated: Vec<usize> = self
            .state
            .pending_invalidated
            .range(delta.merge_base_start..delta.merge_base_end)
            .copied()
            .collect();
        for &b in &cur_invalidated {
            self.state.pending_invalidated.remove(&b);
        }
        for b in delta.restore_pending_invalidated {
            self.state.pending_invalidated.insert(b);
        }

        // Rebuild `live_origins` across `merge_base_start..merge_base_end`.
        let new_origins = rebuild_origins_for_base_range(delta.merge_base_start, delta.merge_base_end, &self.state.structural_patches);
        let new_patch_live_count = new_origins.len();
        self.state
            .live_origins
            .splice(delta.patch_live_start..delta.patch_live_start + delta.patch_current_live_count, new_origins);

        self.state.all_derived_invalidated = delta.restore_all_derived_invalidated;
        self.state.materialized_len = delta.restore_materialized_len;
        self.state.next_id = delta.restore_next_id;

        // 2. Swap `doc.text`, `doc.original_text`, `doc.paragraphs`, `doc.blocks`/`doc.tables`, `doc.pages.sections`.
        let inserted_ids: Vec<String> = delta.restore_paragraphs.iter().map(|p| p.id.clone()).collect();
        let removed_ids: Vec<String> = self.doc.paragraphs[first..first + old_count].iter().map(|p| p.id.clone()).collect();
        let (word_delta, utf16_delta) = splice_doc_text(&mut self.doc, first, old_count, &delta.restore_paragraphs);
        let inverse_paragraphs: Vec<Paragraph> = self.doc.paragraphs.splice(first..first + old_count, delta.restore_paragraphs).collect();

        let delta_count = new_count as isize - old_count as isize;
        let table_id = if let Some(b0) = delta.body_block_first {
            self.doc.blocks.splice(b0..b0 + old_count, inserted_ids.iter().map(|id| Block::Paragraph(id.clone())));
            shift_sections(&mut self.doc.pages, b0, delta_count);
            None
        } else if let Some((t_idx, r_idx, c_idx, cell_start)) = delta.table_cell_loc {
            self.doc.tables[t_idx].rows[r_idx].cells[c_idx]
                .paragraph_ids
                .splice(cell_start..cell_start + old_count, inserted_ids.iter().cloned());
            Some(self.doc.tables[t_idx].id.clone())
        } else {
            None
        };

        // 3. Swap neighbor flags.
        let mut changed_neighbors = Vec::new();
        let inverse_prev_neighbor = delta.restore_prev_neighbor.map(|(i, flags)| {
            let cur = NeighborFlags::of(&self.doc.paragraphs[i]);
            if cur != flags {
                flags.apply(&mut self.doc.paragraphs[i]);
                changed_neighbors.push(i);
            }
            (i, cur)
        });
        let inverse_next_neighbor = delta.restore_next_neighbor.map(|flags| {
            let i = first + new_count;
            let cur = NeighborFlags::of(&self.doc.paragraphs[i]);
            if cur != flags {
                flags.apply(&mut self.doc.paragraphs[i]);
                changed_neighbors.push(i);
            }
            cur
        });

        self.doc.revision = delta.restore_revision;
        self.doc.modified = self.state.modified();

        let pos = TextPosition { paragraph_id: inserted_ids.first().cloned().unwrap_or_default(), offset: 0 };
        let selection = TextRange { anchor: pos.clone(), focus: pos };

        let inverse = DocxRangeDelta {
            first,
            current_count: new_count,
            restore_paragraphs: inverse_paragraphs,
            body_block_first: delta.body_block_first,
            table_cell_loc: delta.table_cell_loc,
            patch_live_start: delta.patch_live_start,
            patch_current_live_count: new_patch_live_count,
            merge_base_start: delta.merge_base_start,
            merge_base_end: delta.merge_base_end,
            restore_patches: inverse_patches,
            restore_pending_edits: inverse_pending_edits,
            restore_pending_invalidated: cur_invalidated,
            restore_prev_neighbor: inverse_prev_neighbor,
            restore_next_neighbor: inverse_next_neighbor,
            restore_all_derived_invalidated: prev_all_derived,
            restore_materialized_len: prev_materialized_len,
            restore_next_id: prev_next_id,
            restore_revision: prev_revision,
            noop_revision_only: false,
        };

        Ok(DocxRangePatch {
            inverse,
            selection,
            first,
            old_count,
            new_count,
            body_block_first: delta.body_block_first,
            table_id,
            removed_ids,
            inserted_ids,
            changed_neighbors,
            word_delta,
            utf16_delta,
        })
    }
}

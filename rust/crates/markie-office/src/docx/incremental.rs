//! Incremental structural edits (split, join, range replace) and compact
//! reversible deltas on `DocxDocument` (ENG-9548).
//!
//! Instead of reparsing all of `word/document.xml` and rebuilding the entire
//! `RichDocument` on Enter, Backspace-at-start, Delete-at-end or cross-paragraph
//! deletions, edits splice only the touched sibling paragraphs in place and
//! store their replacement XML in `State::structural_patches`. Untouched
//! paragraphs remain byte-identical in `State::source` until export or a
//! non-incremental operation materializes the package.

use super::edit::*;
use super::parts::RunFontRule;
use super::structure::{normalize_docx_range, remove_attribute};
use super::{DerivedPatch, PendingRunEdit, State, DocxDocument};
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
    /// Sum of `base_paras[b].derived_len_delta` for `b in base_para_start..base_para_end`.
    pub base_derived_delta: isize,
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
    restore_all_derived_invalidated: bool,
    restore_materialized_len: usize,
    restore_next_id: u64,
    restore_revision: u64,
}

impl DocxRangeDelta {
    /// Approximate heap bytes held by this delta, for bounded history accounting.
    pub fn approx_bytes(&self) -> usize {
        let mut bytes = std::mem::size_of::<Self>();
        for p in &self.restore_paragraphs {
            bytes += std::mem::size_of::<Paragraph>() + p.id.len() + p.text.len() + p.runs.len() * std::mem::size_of::<Run>();
            for r in &p.runs {
                bytes += r.id.len() + r.text.len();
            }
        }
        for (_, sp) in &self.restore_patches {
            bytes += std::mem::size_of::<StructuralPatch>() + sp.xml_len + sp.paragraphs.len() * std::mem::size_of::<PatchedParagraph>();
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
) -> (Vec<(String, String)>, Vec<BaseParaMeta>, isize) {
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
        if fields.paragraphs.contains(&p.start) {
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
    let mut table_idx = 0usize;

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
                                can_structural_edit: check_structural(p),
                            },
                        );
                    }
                }
            }
            table_idx += 1;
        }
    }

    let mut base_paras = Vec::with_capacity(para_starts.len());
    let mut total_derived_delta: isize = 0;
    for (base_idx, (start, _)) in para_starts.iter().enumerate() {
        let derived_len_delta: isize = derived_by_para
            .get(&base_idx)
            .map(|dps| dps.iter().map(|dp| dp.replacement.len() as isize - (dp.end - dp.start) as isize).sum())
            .unwrap_or(0);
        total_derived_delta += derived_len_delta;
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
            });
        } else {
            // Fallback entry (only reachable if a paragraph wasn't directly under body/tc,
            // which cannot happen in editable docs; mark non-structural-editable to stay safe).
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
            });
        }
    }
    (body_ns, base_paras, total_derived_delta)
}

fn ancestor_ns_scope<'a>(body_ns: &'a [(String, String)], ancestor_ns: Option<&'a [(String, String)]>, own_ns: &'a [(String, String)]) -> (Vec<String>, BTreeMap<String, String>) {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut ordered: Vec<String> = Vec::new();
    for (name, value) in body_ns.iter().chain(ancestor_ns.unwrap_or(&[]).iter()).chain(own_ns.iter()) {
        if map.insert(name.clone(), value.clone()).is_none() {
            ordered.push(name.clone());
        }
    }
    (ordered, map)
}

/// Materialize a single untouched base paragraph (applying its derived-marker
/// removals and any pending run edits) and parse just that one `<w:p>` into a
/// `PatchedParagraph`.
fn materialize_base_paragraph(state: &State, doc_para: &Paragraph, base_idx: usize) -> Result<PatchedParagraph> {
    let meta = &state.edit_index.base_paras[base_idx];
    let base_xml = &state.source[meta.start..meta.end];

    let mut local_patches: Vec<(usize, usize, &str)> = Vec::new();
    if let Some(derived) = state.edit_index.derived_by_para.get(&base_idx) {
        for dp in derived {
            if !dp.cache_split_run_id.as_ref().is_some_and(|id| state.pending_edits.contains_key(id)) {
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

    // Parse just this single `<w:p>` inside a synthetic wrapper carrying the
    // exact ancestor namespace declarations from `<w:document>`..`<w:tc>`.
    let (ordered_anc, anc_map) = ancestor_ns_scope(&state.edit_index.body_ns, meta.ancestor_ns.as_deref().map(Vec::as_slice), &[]);
    let mut wrap_open = String::from("<_mwrap");
    for name in &ordered_anc {
        wrap_open.push_str(&format!(" {name}=\"{}\"", escape_xml_text(&anc_map[name])?.replace('"', "&quot;")));
    }
    wrap_open.push('>');
    let shift = wrap_open.len();
    let wrapped = format!("{wrap_open}{xml}</_mwrap>");
    let root = parse_xml(&wrapped)?;
    let p = root.children.first().ok_or_else(|| invalid("invalid-edit", "Failed to parse paragraph fragment."))?;

    let ppr_range = word_child(Some(p), "pPr").map(|n| (n.start - shift, n.end - shift));
    let w14_id_attrs: Vec<String> = p
        .attributes
        .iter()
        .filter(|a| a.namespace == W14 && (a.local_name == "paraId" || a.local_name == "textId"))
        .map(|a| a.name.clone())
        .collect();
    let own_ns = xmlns_attrs(p);

    let xml_runs: Vec<&XmlElement> = p.children.iter().filter(|n| is_word(n, "r")).collect();
    let mut runs = Vec::with_capacity(xml_runs.len());
    for (r_idx, r) in xml_runs.iter().enumerate() {
        let model_run = doc_para.runs.get(r_idx);
        let run_id = model_run.map(|mr| mr.id.clone()).unwrap_or_default();
        let font_rule = state.edit_index.run_nodes.get(&run_id).and_then(|n| n.font_rule.clone());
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

    Ok(PatchedParagraph {
        id: doc_para.id.clone(),
        xml,
        name: p.name.clone(),
        namespace: p.namespace.clone(),
        start_tag_end: p.start_tag_end - shift,
        ppr_range,
        w14_id_attrs,
        own_ns,
        ancestor_ns: meta.ancestor_ns.clone(),
        parent_id: meta.parent_id,
        table_cell: meta.table_cell,
        runs,
    })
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
    let prev_idx = match (body_block_first, table_cell_loc) {
        (Some(b0), _) if b0 > 0 && matches!(doc.blocks.get(b0 - 1), Some(Block::Paragraph(_))) => Some(first - 1),
        (None, Some((_, _, _, cell_start))) if cell_start > 0 => Some(first - 1),
        _ => None,
    };
    let next_idx = match (body_block_first, table_cell_loc) {
        (Some(b0), _) if matches!(doc.blocks.get(b0 + count), Some(Block::Paragraph(_))) => Some(first + count),
        (None, Some((t, r, c, cell_start))) if cell_start + count < doc.tables[t].rows[r].cells[c].paragraph_ids.len() => Some(first + count),
        _ => None,
    };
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
                let derived_active = self.all_derived_invalidated || self.pending_invalidated.contains(&b);
                if derived_active && let Some(derived) = self.edit_index.derived_by_para.get(&b) {
                    for dp in derived {
                        if !dp.cache_split_run_id.as_ref().is_some_and(|id| self.pending_edits.contains_key(id)) {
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

    /// Sum of `derived_len_delta` across all base paragraphs that are NOT yet
    /// invalidated (neither in `pending_invalidated` nor inside any `structural_patches`).
    pub(crate) fn uninvalidated_derived_delta(&self) -> isize {
        let mut accounted: isize = 0;
        for &b in &self.pending_invalidated {
            accounted += self.edit_index.base_paras[b].derived_len_delta;
        }
        for sp in self.structural_patches.values() {
            accounted += sp.base_derived_delta;
        }
        self.edit_index.total_derived_len_delta - accounted
    }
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

        // Fall back for numbered lists, zero-run first paragraph, or cross-style multiline paste
        // so `StyleResolver` and list counters stay 100% exact.
        let lines: Vec<&str> = text.split('\n').collect();
        if self.doc.paragraphs[first].runs.is_empty() {
            return Ok(InPlaceRangeOutcome::Fallback);
        }
        if first != last && lines.len() > 1 && self.doc.paragraphs[first].style_id != self.doc.paragraphs[last].style_id {
            return Ok(InPlaceRangeOutcome::Fallback);
        }
        for p in &self.doc.paragraphs[first..=last] {
            if p.list_number.is_some()
                || p.list_kind == Some(ListKind::Numbered)
                || (p.display.marker.is_some() && p.list_kind != Some(ListKind::Bullet))
            {
                return Ok(InPlaceRangeOutcome::Fallback);
            }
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
            LiveOrigin::Base(b) => materialize_base_paragraph(&self.state, &self.doc.paragraphs[first], b)?,
            LiveOrigin::Patched { patch_key, slot } => self.state.structural_patches[&patch_key].paragraphs[slot].clone(),
        };
        let last_pat = if last == first {
            first_pat.clone()
        } else {
            match self.state.live_origins[last] {
                LiveOrigin::Base(b) => materialize_base_paragraph(&self.state, &self.doc.paragraphs[last], b)?,
                LiveOrigin::Patched { patch_key, slot } => self.state.structural_patches[&patch_key].paragraphs[slot].clone(),
            }
        };

        // Check `pPr` identity on single-line cross-paragraph join (`structure.rs` line 108).
        let last_length = self.doc.paragraphs[last].text.len();
        if first != last && lines.len() == 1 && end.offset < last_length && ppr_slice(&first_pat) != ppr_slice(&last_pat) {
            return Err(fail("Joining paragraphs with different paragraph properties would change suffix formatting."));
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

        // Build all new `PatchedParagraph`s and `Paragraph` models (tentatively advancing `next_id`,
        // rolling it back if `max_entry_bytes` fails!).
        let prev_next_id = self.state.next_id;
        let mut temp_state_next_id = self.state.next_id;
        let first_model = &self.doc.paragraphs[first];
        let last_model = &self.doc.paragraphs[last];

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
                runs: runs_with_ids,
            });
        }

        // Build merged `StructuralPatch`.
        let mut merged_paras = Vec::with_capacity(prefix_patched.len() + new_patched_paras.len() + suffix_patched.len());
        merged_paras.extend(prefix_patched);
        merged_paras.extend(new_patched_paras);
        merged_paras.extend(suffix_patched);
        let merged_xml_len: usize = merged_paras.iter().map(|p| p.xml.len()).sum();
        let merged_base_start = self.state.edit_index.base_paras[merge_base_start].start;
        let merged_base_end = self.state.edit_index.base_paras[merge_base_end - 1].end;
        let merged_base_derived_delta: isize = self.state.edit_index.base_paras[merge_base_start..merge_base_end]
            .iter()
            .map(|m| m.derived_len_delta)
            .sum();

        // Compute exact next `materialized_len` and validate against `max_entry_bytes` before mutating.
        let old_region_len = self.state.region_materialized_len(merge_base_start, merge_base_end);
        let mut next_mat_len = self.state.materialized_len as isize - old_region_len as isize + merged_xml_len as isize;
        let prev_all_derived = self.state.all_derived_invalidated;
        if !prev_all_derived {
            // Flipping `all_derived_invalidated` to `true` applies derived patches to every
            // base paragraph outside `merge_base_start..merge_base_end`, existing `structural_patches`,
            // and `pending_invalidated`.
            let mut region_uninvalidated: isize = 0;
            let mut b = merge_base_start;
            while b < merge_base_end {
                if let Some(sp) = self.state.structural_patches.get(&b) {
                    b = sp.base_para_end;
                } else {
                    if !self.state.pending_invalidated.contains(&b) {
                        region_uninvalidated += self.state.edit_index.base_paras[b].derived_len_delta;
                    }
                    b += 1;
                }
            }
            let outside_uninvalidated = self.state.uninvalidated_derived_delta() - region_uninvalidated;
            next_mat_len += outside_uninvalidated;
        }
        if next_mat_len < 0 || (next_mat_len as usize) > self.state.limits.max_entry_bytes {
            return Err(invalid("edit-limit", "Range edit exceeds the document-part size limit."));
        }

        // ---- Commit in place (infallible from here on) ----
        let prev_materialized_len = self.state.materialized_len;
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
            base_derived_delta: merged_base_derived_delta,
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

        self.state.all_derived_invalidated = true;
        self.state.materialized_len = next_mat_len as usize;
        self.state.next_id = temp_state_next_id;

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

        // Caret position after edit (`structure.rs` lines 216-219).
        let caret_para_id = inserted_ids[inserted_ids.len() - 1].clone();
        let caret_offset = (if lines.len() == 1 { start.offset } else { 0 }) + lines[lines.len() - 1].len();
        let pos = TextPosition { paragraph_id: caret_para_id, offset: caret_offset };
        let selection = TextRange { anchor: pos.clone(), focus: pos };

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
    /// symmetric delta that replays it in the opposite direction.
    pub fn restore_range_in_place(&mut self, delta: DocxRangeDelta) -> Result<DocxRangePatch> {
        let first = delta.first;
        let old_count = delta.current_count;
        let new_count = delta.restore_paragraphs.len();
        if first + old_count > self.doc.paragraphs.len()
            || delta.patch_live_start + delta.patch_current_live_count > self.state.live_origins.len()
        {
            return Err(invalid("invalid-edit", "Structural history delta does not match the current document."));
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

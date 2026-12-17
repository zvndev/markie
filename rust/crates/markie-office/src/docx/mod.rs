//! Clean-room DOCX engine from ECMA-376 Parts 1 and 2 (WordprocessingML, OPC),
//! W3C XML and PKWARE APPNOTE. Ported from `src/lib/office/docx.ts`.
//!
//! This is NOT a Word-compatible layout or review engine. It safely edits a
//! deliberately narrow subset. Content outside it (a text box, a footnote, a
//! nested table) is locked: shown, saved as it arrived and not edited, while
//! the rest of the file is (locks.rs). A file whose problem is not one such
//! part opens read-only. An untouched document exports its original bytes;
//! edits rewrite only the parts they own.

mod edit;
pub mod fonts;
mod incremental;
mod links;
mod locks;
mod media;
mod parts;
mod review;
mod structure;
mod display;
mod notes;
mod drawing;
mod pages;

use crate::error::{OfficeError, Result};
use crate::model::*;
use crate::xml::{XMLNS_NAMESPACE, XML_NAMESPACE, XmlElement, escape_xml_text, parse_xml, utf16_len, xml_attribute, xml_descendants};
use crate::zip::{DEFAULT_ZIP_LIMITS, ZipEntry, ZipLimits, read_zip, resolve_zip_limits, write_zip};
use edit::*;
use incremental::{BaseParaMeta, LiveOrigin, PatchedParagraph, StructuralPatch, collect_base_para_meta};
use links::*;
use locks::{Locks, editable_root, find_locks, no_list};
use media::*;
use parts::*;
use review::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

pub use edit::{XmlEncoding, decode_docx_xml, encode_docx_xml};
pub use incremental::{DocxRangeDelta, DocxRangePatch, InPlaceRangeOutcome};
pub use links::safe_docx_hyperlink_target;
pub use media::{Bitmap, inspect_docx_bitmap};
pub use structure::grapheme_boundary;
pub use pages::format_page_number;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = DOCX_R;
const R_STRICT: &str = DOCX_R_STRICT;
const REL: &str = DOCX_REL;
const CT: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
const MAIN_TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const VML: &str = "urn:schemas-microsoft-com:vml";
const OFFICE: &str = "urn:schemas-microsoft-com:office:office";
const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// Insertion-ordered part overrides (a JavaScript `Map`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PartMap(Vec<(String, Vec<u8>)>);
impl PartMap {
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, d)| d.as_slice())
    }
    pub fn set(&mut self, name: &str, data: Vec<u8>) {
        match self.0.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = data,
            None => self.0.push((name.to_string(), data)),
        }
    }
    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(n, _)| n != name);
    }
    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(n, _)| n == name)
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = &(String, Vec<u8>)> {
        self.0.iter()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CacheSplitRun {
    pub run_start_tag_end: usize,
    pub run_end_tag_start: usize,
    pub prefix: String,
    pub suffix: String,
    pub first_open_preserved: String,
}

#[derive(Clone, Debug)]
pub(crate) struct TextNode {
    start: usize,
    start_tag_end: usize,
    end: usize,
    name: String,
    text: String,
    base_para_idx: usize,
    paragraph_id: String,
    run_index: usize,
    cache_split: Option<CacheSplitRun>,
    font_rule: Option<RunFontRule>,
    break_after_text: Vec<bool>,
}

#[derive(Clone, Debug)]
pub(crate) struct DerivedPatch {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) replacement: String,
    pub(crate) cache_split_run_id: Option<String>,
    pub(crate) is_proof_err: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum DerivedInvalidation {
    #[default]
    None,
    /// Strip `w:lastRenderedPageBreak` and merge cache-split runs across untouched
    /// base paragraphs (matching `invalidate_docx_derived(state, false, None)`).
    LayoutOnly,
    /// Strip both `w:lastRenderedPageBreak` and `w:proofErr` across untouched base
    /// paragraphs (matching `invalidate_docx_derived(state, true, None)`).
    All,
}

pub(crate) type CellStyleLayers = (Vec<XmlElement>, Vec<XmlElement>);

#[derive(Clone, Debug, Default)]
pub(crate) struct EditIndex {
    pub(crate) run_nodes: HashMap<String, TextNode>,
    pub(crate) derived_by_para: HashMap<usize, Vec<DerivedPatch>>,
    pub(crate) total_derived_len_delta: isize,
    pub(crate) total_layout_derived_len_delta: isize,
    pub(crate) inline_images_by_para: HashMap<String, Vec<(usize, usize)>>,
    pub(crate) page_breaks_by_para: HashMap<String, Vec<usize>>,
    pub(crate) notes_by_para: HashMap<String, Vec<usize>>,
    pub(crate) hyperlinks_by_para: HashMap<String, Vec<usize>>,
    pub(crate) base_paras: Vec<BaseParaMeta>,
    pub(crate) body_ns: Vec<(String, String)>,
    pub(crate) style_resolver: Option<Arc<StyleResolver>>,
    pub(crate) list_display: Option<Arc<display::ListDisplay>>,
    pub(crate) cell_style_layers: HashMap<(usize, usize, usize), CellStyleLayers>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingRunEdit {
    pub(crate) text: String,
    pub(crate) xml: String,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// Summary of an in-place run text edit on a `DocxDocument`, for compact undo
/// history and incremental view updates.
#[derive(Clone, Debug)]
pub struct DocxTextPatch {
    /// Run edits that restore the prior text of every changed run.
    pub inverse: Vec<TextEdit>,
    /// Base paragraph indices whose proofing/pagination caches (`w:proofErr`,
    /// `w:lastRenderedPageBreak`) were newly invalidated by this edit.
    pub newly_invalidated: Vec<usize>,
    /// The document's `revision` before this edit.
    pub previous_revision: u64,
    /// Sorted, deduplicated indices into `RichDocument::paragraphs` of touched paragraphs.
    pub changed_paragraphs: Vec<usize>,
    /// Change in whitespace-delimited word count across touched paragraphs.
    pub word_delta: isize,
    /// Change in UTF-16 code unit count across touched paragraphs.
    pub utf16_delta: isize,
}

/// The engine session behind one snapshot. Cheap to clone: package bytes,
/// base XML source, identities and run index are shared via `Arc`.
#[derive(Clone, Debug)]
pub(crate) struct State {
    pub source: Arc<String>,
    pub identities: Arc<BTreeMap<usize, String>>,
    /// The parts of `source` that are shown but never changed.
    pub(crate) locks: Arc<Locks>,
    pub(crate) locked_content: Arc<Vec<LockedContent>>,
    pub next_id: u64,
    pub entries: Arc<Vec<ZipEntry>>,
    pub main_part: String,
    pub part_overrides: PartMap,
    pub deleted_parts: BTreeSet<String>,
    pub next_image_id: Option<u64>,
    pub next_revision_id: Option<u64>,
    original: Arc<Vec<u8>>,
    original_source: Arc<String>,
    pub(crate) edit_index: Arc<EditIndex>,
    original_run_nodes: Arc<HashMap<String, (String, String)>>,
    pub(crate) pending_edits: BTreeMap<String, PendingRunEdit>,
    pub(crate) pending_invalidated: BTreeSet<usize>,
    pub(crate) structural_patches: BTreeMap<usize, StructuralPatch>,
    pub(crate) live_origins: Vec<LiveOrigin>,
    pub(crate) patched_run_locs: HashMap<String, (usize, usize, usize)>,
    pub(crate) all_derived_invalidated: DerivedInvalidation,
    base_matches_original: bool,
    pub(crate) materialized_len: usize,
    pub(crate) limits: ZipLimits,
    encodings: Arc<HashMap<String, XmlEncoding>>,
}

impl State {
    /// `${prefix}${nextId++}`
    pub(crate) fn fresh(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}{}", self.next_id);
        self.next_id += 1;
        id
    }
    pub(crate) fn insert_identity(&mut self, offset: usize, id: String) {
        Arc::make_mut(&mut self.identities).insert(offset, id);
    }
    pub(crate) fn ensure_identity(&mut self, offset: usize, prefix: &str) {
        if !self.identities.contains_key(&offset) {
            let id = self.fresh(prefix);
            Arc::make_mut(&mut self.identities).insert(offset, id);
        }
    }
    pub(crate) fn replace_source(&mut self, source: String, identities: BTreeMap<usize, String>, locks: Locks) {
        self.base_matches_original = source.len() == self.original_source.len() && source == *self.original_source;
        self.materialized_len = source.len();
        self.source = Arc::new(source);
        self.identities = Arc::new(identities);
        self.locks = Arc::new(locks);
        self.pending_edits.clear();
        self.pending_invalidated.clear();
        self.structural_patches.clear();
        self.live_origins.clear();
        self.patched_run_locs.clear();
        self.all_derived_invalidated = DerivedInvalidation::None;
    }
    /// Entries (minus deletions) then new overrides, as `docxEntries` lists them.
    pub(crate) fn all_part_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.entries.iter().filter(|e| !self.deleted_parts.contains(&e.name)).map(|e| e.name.clone()).collect();
        for (name, _) in self.part_overrides.iter() {
            if !self.deleted_parts.contains(name) && !names.contains(name) {
                names.push(name.clone());
            }
        }
        names
    }
    fn entries_out(&self) -> Vec<ZipEntry> {
        self.all_part_names().into_iter().map(|name| {
            let data = parts::docx_part(self, &name).unwrap_or_default().to_vec();
            ZipEntry { name, data }
        }).collect()
    }
    fn has_deferred_changes(&self) -> bool {
        !self.pending_edits.is_empty()
            || !self.pending_invalidated.is_empty()
            || !self.structural_patches.is_empty()
            || self.all_derived_invalidated != DerivedInvalidation::None
    }
    fn pending_patches(&self) -> Vec<Patch> {
        let derived_count = if self.all_derived_invalidated != DerivedInvalidation::None {
            self.edit_index.derived_by_para.len() * 2
        } else {
            self.pending_invalidated.len() * 2
        };
        let mut patches = Vec::with_capacity(self.pending_edits.len() + self.structural_patches.len() + derived_count);
        for sp in self.structural_patches.values() {
            let mut joined = String::with_capacity(sp.xml_len);
            for p in &sp.paragraphs {
                joined.push_str(&p.xml);
            }
            patches.push(Patch::new(sp.base_start, sp.base_end, joined));
        }
        match self.all_derived_invalidated {
            DerivedInvalidation::All => {
                for (&base_idx, derived) in &self.edit_index.derived_by_para {
                    if self.is_base_para_patched(base_idx) {
                        continue;
                    }
                    for dp in derived {
                        if !dp.cache_split_run_id.as_ref().is_some_and(|id| self.pending_edits.contains_key(id)) {
                            patches.push(Patch::new(dp.start, dp.end, dp.replacement.clone()));
                        }
                    }
                }
            }
            DerivedInvalidation::LayoutOnly => {
                for (&base_idx, derived) in &self.edit_index.derived_by_para {
                    if self.is_base_para_patched(base_idx) {
                        continue;
                    }
                    let include_proof = self.pending_invalidated.contains(&base_idx);
                    for dp in derived {
                        if (include_proof || !dp.is_proof_err)
                            && !dp.cache_split_run_id.as_ref().is_some_and(|id| self.pending_edits.contains_key(id))
                        {
                            patches.push(Patch::new(dp.start, dp.end, dp.replacement.clone()));
                        }
                    }
                }
            }
            DerivedInvalidation::None => {
                for &base_idx in &self.pending_invalidated {
                    if let Some(derived) = self.edit_index.derived_by_para.get(&base_idx) {
                        for dp in derived {
                            if !dp.cache_split_run_id.as_ref().is_some_and(|id| self.pending_edits.contains_key(id)) {
                                patches.push(Patch::new(dp.start, dp.end, dp.replacement.clone()));
                            }
                        }
                    }
                }
            }
        }
        for edit in self.pending_edits.values() {
            patches.push(Patch::new(edit.start, edit.end, edit.xml.clone()));
        }
        patches
    }
    /// Apply deferred text edits, structural patches and derived-marker removals into a serialized XML string.
    fn materialize_source(&self) -> String {
        if !self.has_deferred_changes() {
            return (*self.source).clone();
        }
        let mut patches = self.pending_patches();
        patches.sort_by_key(|p| p.start);
        let mut out = String::with_capacity(self.materialized_len);
        let mut cursor = 0;
        for patch in &patches {
            out.push_str(&self.source[cursor..patch.start]);
            out.push_str(&patch.text);
            cursor = patch.end;
        }
        out.push_str(&self.source[cursor..]);
        debug_assert_eq!(out.len(), self.materialized_len);
        out
    }
    /// Materialize deferred text edits and structural patches into `source` and
    /// `identities` for full-rebuild operations, preserving every live paragraph
    /// and run identity across `structural_patches`.
    fn materialize(&self) -> Result<State> {
        if !self.has_deferred_changes() {
            return Ok(self.clone());
        }
        let mut patches = self.pending_patches();
        patches.sort_by_key(|p| p.start);
        for (i, p) in patches.iter().enumerate() {
            if p.end < p.start || p.end > self.source.len() || (i > 0 && p.start < patches[i - 1].end) {
                return Err(invalid("invalid-edit", "Overlapping source edits."));
            }
            if self.locks.touched_by(p.start, p.end) {
                return Err(locked_content());
            }
        }
        let locks = self.locks.shifted(patches.iter().map(|p| (p.start, p.end, p.text.len())));
        let mut identities = BTreeMap::new();
        for (offset, id) in self.identities.iter() {
            let mut displacement: isize = 0;
            let mut deleted = false;
            for patch in &patches {
                if *offset >= patch.end {
                    displacement += patch.text.len() as isize - (patch.end - patch.start) as isize;
                } else if *offset >= patch.start {
                    if !(*offset == patch.start && patch.preserve_identity) {
                        deleted = true;
                    }
                    break;
                }
            }
            if !deleted {
                identities.insert((*offset as isize + displacement) as usize, id.clone());
            }
        }
        // Re-insert exact live paragraph and run identities for every structural patch.
        for sp in self.structural_patches.values() {
            let mut displacement: isize = 0;
            for patch in &patches {
                if sp.base_start >= patch.end {
                    displacement += patch.text.len() as isize - (patch.end - patch.start) as isize;
                } else {
                    break;
                }
            }
            let mut para_offset = (sp.base_start as isize + displacement) as usize;
            for para in &sp.paragraphs {
                identities.insert(para_offset, para.id.clone());
                for run in &para.runs {
                    identities.insert(para_offset + run.start, run.id.clone());
                }
                para_offset += para.xml.len();
            }
        }
        let mut source = String::with_capacity(self.materialized_len);
        let mut cursor = 0;
        for patch in &patches {
            source.push_str(&self.source[cursor..patch.start]);
            source.push_str(&patch.text);
            cursor = patch.end;
        }
        source.push_str(&self.source[cursor..]);
        debug_assert_eq!(source.len(), self.materialized_len);
        let mut next = self.clone();
        next.replace_source(source, identities, locks);
        index_docx_identities(&mut next)?;
        Ok(next)
    }
    /// Compare the materialized XML against `original_source` without allocating
    /// a full copy of `word/document.xml`.
    fn materialized_eq_original(&self) -> bool {
        if self.materialized_len != self.original_source.len() {
            return false;
        }
        if !self.has_deferred_changes() {
            return self.base_matches_original || *self.source == *self.original_source;
        }
        let mut patches = self.pending_patches();
        patches.sort_by_key(|p| p.start);
        let orig = self.original_source.as_bytes();
        let src = self.source.as_bytes();
        let mut src_pos = 0usize;
        let mut orig_pos = 0usize;
        for p in &patches {
            let gap = p.start - src_pos;
            if gap > 0 {
                if !(self.base_matches_original && orig_pos == src_pos)
                    && src[src_pos..p.start] != orig[orig_pos..orig_pos + gap]
                {
                    return false;
                }
                orig_pos += gap;
            }
            let pb = p.text.as_bytes();
            if pb != &orig[orig_pos..orig_pos + pb.len()] {
                return false;
            }
            orig_pos += pb.len();
            src_pos = p.end;
        }
        let tail = src.len() - src_pos;
        if tail > 0 && !(self.base_matches_original && orig_pos == src_pos) {
            return src[src_pos..] == orig[orig_pos..];
        }
        true
    }
    pub(crate) fn modified(&self) -> bool {
        if !self.part_overrides.is_empty() || !self.deleted_parts.is_empty() {
            return true;
        }
        if self.base_matches_original && !self.has_deferred_changes() {
            return false;
        }
        !self.materialized_eq_original()
    }
}

/// An opened DOCX snapshot. Operations return a new snapshot; old ones stay
/// valid (undo history), exactly like the immutable TypeScript snapshots.
#[derive(Clone, Debug)]
pub struct DocxDocument {
    pub doc: RichDocument,
    state: State,
}

impl DocxDocument {
    /// The XML of each part that stays as it is, in document order. No edit
    /// changes any of it, which is what the random-edit tests check.
    pub fn locked_source(&self) -> Result<Vec<String>> {
        let state = self.state.materialize()?;
        Ok(state.locks.ranges().map(|(start, end)| state.source[start..end].to_string()).collect())
    }
}

impl std::ops::Deref for DocxDocument {
    type Target = RichDocument;
    fn deref(&self) -> &RichDocument {
        &self.doc
    }
}

fn err(code: &str, message: &str) -> OfficeError {
    OfficeError::docx(code, message)
}

pub(crate) fn relationship_source(name: &str) -> Result<String> {
    if name == "_rels/.rels" {
        return Ok(String::new());
    }
    let bad = || err("invalid-relationships", &format!("Invalid relationships part: {name}"));
    let file = name.strip_suffix(".rels").ok_or_else(bad)?;
    let (dir, base) = match file.rfind("_rels/") {
        Some(i) if i == 0 || file.as_bytes()[i - 1] == b'/' => (&file[..i], &file[i + 6..]),
        _ => return Err(bad()),
    };
    if base.is_empty() || base.contains('/') {
        return Err(bad());
    }
    Ok(format!("{dir}{base}"))
}

fn resolve_target(source: &str, target: &str) -> Result<String> {
    // Parent walks are allowed inside the package; aliases, schemes and backslashes fail shut.
    let bad = |m: &str| err("invalid-relationships", m);
    if target.is_empty() || target.chars().any(|c| c == '\\' || (c as u32) <= 0x20 || c == '\u{7f}' || matches!(c, ':' | '%' | '?' | '#')) || target.starts_with("//") {
        return Err(bad("Unsupported or unsafe internal relationship target."));
    }
    let mut pieces: Vec<&str> = if target.starts_with('/') { vec![] } else { source.split('/').collect() };
    if !target.starts_with('/') {
        pieces.pop();
    }
    for piece in target.strip_prefix('/').unwrap_or(target).split('/') {
        if piece.is_empty() || piece == "." {
            return Err(bad("Ambiguous relationship target."));
        }
        if piece == ".." {
            if pieces.pop().is_none() {
                return Err(bad("Relationship escapes the package."));
            }
        } else {
            pieces.push(piece);
        }
    }
    Ok(pieces.join("/"))
}

#[derive(Clone, Debug)]
struct Relationship {
    id: String,
    kind: String,
    target: String,
    external: bool,
}

fn parse_relationships(name: &str, root: &XmlElement, parts: &HashSet<String>) -> Result<Vec<Relationship>> {
    let source = relationship_source(name)?;
    let bad = |m: &str| err("invalid-relationships", m);
    if !source.is_empty() && !parts.contains(&source) {
        return Err(bad("Relationships source part is missing."));
    }
    if root.namespace != REL || root.local_name != "Relationships" || !ws_only(&root.text) {
        return Err(bad("Invalid package relationships root."));
    }
    let mut ids = HashSet::new();
    let mut out = Vec::new();
    for node in &root.children {
        let (id, kind, target, mode) = (node.plain("Id"), node.plain("Type"), node.plain("Target"), node.plain("TargetMode"));
        let type_ok = kind.is_some_and(|t| {
            t.find("://").is_some_and(|i| i > 0 && t.as_bytes()[0].is_ascii_alphabetic() && t[..i].bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b)))
        });
        let invalid_node = node.namespace != REL
            || node.local_name != "Relationship"
            || !node.children.is_empty()
            || !ws_only(&node.text)
            || id.is_none_or(|i| i.is_empty() || i.chars().any(char::is_whitespace) || ids.contains(i))
            || !type_ok
            || target.is_none_or(str::is_empty)
            || mode.is_some_and(|m| m != "Internal" && m != "External")
            || node.attributes.iter().any(|a| a.namespace != XMLNS_NAMESPACE && (!a.namespace.is_empty() || !["Id", "Type", "Target", "TargetMode"].contains(&a.name.as_str())));
        if invalid_node {
            return Err(bad("Invalid, duplicate or unsupported package relationship."));
        }
        ids.insert(id.unwrap().to_string());
        let external = mode == Some("External");
        let resolved = if external { target.unwrap().to_string() } else { resolve_target(&source, target.unwrap())? };
        if !external && (!parts.contains(&resolved) || resolved.ends_with('/') || resolved == "[Content_Types].xml" || resolved.ends_with(".rels")) {
            return Err(bad(&format!("Relationship points to a missing or invalid part: {resolved}")));
        }
        out.push(Relationship { id: id.unwrap().to_string(), kind: kind.unwrap().to_string(), target: resolved, external });
    }
    Ok(out)
}

fn content_types(root: &XmlElement, names: &[String]) -> Result<Vec<(String, String)>> {
    let bad = |m: &str| err("invalid-content-types", m);
    if root.namespace != CT || root.local_name != "Types" || !ws_only(&root.text) {
        return Err(bad("DOCX has no valid content-types manifest."));
    }
    let set: HashSet<&str> = names.iter().map(String::as_str).collect();
    let mut defaults: HashMap<String, String> = HashMap::new();
    let mut overrides: HashMap<String, String> = HashMap::new();
    for node in &root.children {
        let kind = node.plain("ContentType");
        let kind_ok = kind.is_some_and(|t| t.split_once('/').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('/') && !t.chars().any(char::is_whitespace)));
        if node.namespace != CT || !kind_ok || !node.children.is_empty() || !ws_only(&node.text) {
            return Err(bad("Invalid content-type declaration."));
        }
        let allowed: &[&str] = if node.local_name == "Default" { &["Extension", "ContentType"] } else { &["PartName", "ContentType"] };
        if node.attributes.iter().any(|a| a.namespace != XMLNS_NAMESPACE && (!a.namespace.is_empty() || !allowed.contains(&a.name.as_str()))) {
            return Err(bad("Unsupported content-type attributes."));
        }
        match node.local_name.as_str() {
            "Default" => {
                let ext = node.plain("Extension");
                let ok = ext.is_some_and(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'));
                let lower = ext.unwrap_or("").to_lowercase();
                if !ok || defaults.contains_key(&lower) {
                    return Err(bad("Invalid or duplicate default content type."));
                }
                defaults.insert(lower, kind.unwrap().to_string());
            }
            "Override" => {
                let name = node.plain("PartName");
                let part = name.and_then(|n| n.strip_prefix('/'));
                match part {
                    Some(p) if set.contains(p) && !overrides.contains_key(p) => {
                        overrides.insert(p.to_string(), kind.unwrap().to_string());
                    }
                    _ => return Err(bad("Invalid or duplicate content-type override.")),
                }
            }
            _ => return Err(bad("Unknown content-type declaration.")),
        }
    }
    let mut result = Vec::new();
    for name in names {
        if name == "[Content_Types].xml" || name.ends_with('/') {
            continue;
        }
        let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
        let Some(kind) = overrides.get(name).or_else(|| defaults.get(&ext)) else {
            return Err(bad(&format!("Part has no declared content type: {name}")));
        };
        if name.ends_with(".rels") && kind != "application/vnd.openxmlformats-package.relationships+xml" {
            return Err(bad("Relationships part has an invalid content type."));
        }
        result.push((name.clone(), kind.clone()));
    }
    Ok(result)
}

/// A paragraph's runs in document order, read once. Word writes a text box
/// or shape twice, in `mc:Choice` for itself and in `mc:Fallback` for older
/// readers, so the fallback copy is skipped. A text box's own paragraphs are
/// not the paragraph's runs: they are drawn in the box (drawing.rs). Both
/// are locked (locks.rs).
fn runs_once(paragraph: &XmlElement) -> Vec<&XmlElement> {
    let mut result = Vec::new();
    let mut stack = vec![paragraph];
    while let Some(current) = stack.pop() {
        if is_word(current, "r") {
            result.push(current);
        }
        for child in current.children.iter().rev() {
            if !(child.local_name == "Fallback" && child.namespace == MC) && !is_word(child, "txbxContent") {
                stack.push(child);
            }
        }
    }
    result
}

fn allowed_children(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "document" => &["body"],
        "body" => &["p", "tbl", "sectPr", "bookmarkStart", "bookmarkEnd"],
        "p" => &["pPr", "commentRangeStart", "bookmarkStart", "bookmarkEnd", "r", "hyperlink", "ins", "del", "commentRangeEnd", "proofErr"],
        "r" => &["rPr", "t", "delText", "br", "tab", "cr", "commentReference", "drawing", "pict", "lastRenderedPageBreak", "fldChar", "instrText"],
        "hyperlink" | "ins" | "del" => &["r"],
        "tbl" => &["tblPr", "tblGrid", "tr"],
        "tr" => &["trPr", "tblPrEx", "tc"],
        "tc" => &["tcPr", "p"],
        _ => return None,
    })
}
fn allowed_attributes(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "document" | "body" | "p" | "r" | "tr" | "tbl" | "tc" | "t" | "delText" | "instrText" | "tab" | "cr" | "lastRenderedPageBreak" => &[],
        "br" => &["type", "clear"],
        "fldChar" => &["fldCharType", "dirty", "fldLock"],
        "commentRangeStart" | "commentRangeEnd" | "commentReference" => &["id"],
        "bookmarkStart" => &["id", "name", "colFirst", "colLast", "displacedByCustomXml"],
        "bookmarkEnd" => &["id", "displacedByCustomXml"],
        "ins" | "del" => &["id", "author", "date"],
        "hyperlink" => &["history", "tooltip", "anchor", "docLocation", "tgtFrame"],
        "proofErr" => &["type"],
        _ => return None,
    })
}
const PROPERTY_CONTAINERS: &[&str] = &["pPr", "rPr", "sectPr", "tblPr", "trPr", "tcPr", "tblGrid", "tblPrEx"];
const PROPERTY_REVISIONS: &[&str] = &["pPrChange", "rPrChange", "sectPrChange", "ins", "del", "moveFrom", "moveTo", "numberingChange"];
const REPEATABLE_PROPERTIES: &[&str] = &["headerReference", "footerReference", "gridCol"];
const HIDDEN_TEXT: &[&str] = &["vanish", "specVanish"];
const OPAQUE_INLINE: &[&str] = &["hyperlink", "br", "pict", "bookmarkStart", "bookmarkEnd", "tab", "cr", "fldChar", "instrText"];
const EDITED_PROPERTY_CONTAINERS: &[&str] = &["pPr", "rPr", "sectPr"];
const SAFE_OFFICE_DEPENDENCIES: &[&str] = &[
    "officeDocument", "styles", "theme", "fontTable", "settings", "webSettings", "extended-properties", "custom-properties", "comments",
    "numbering", "image", "header", "footer", "font", "customXml", "customXmlProps",
    // Shown by locked content, or not at all, and never rewritten.
    "footnotes", "endnotes", "chart", "chartUserShapes", "diagramData", "diagramLayout", "diagramQuickStyle", "diagramColors", "glossaryDocument",
];
const SAFE_EXTENSION_DEPENDENCIES: &[&str] = &[
    "http://schemas.microsoft.com/office/2007/relationships/stylesWithEffects",
    "http://schemas.microsoft.com/office/2011/relationships/webextension",
    "http://schemas.microsoft.com/office/2011/relationships/webextensiontaskpanes",
    "http://schemas.microsoft.com/office/2011/relationships/people",
    "http://schemas.microsoft.com/office/2011/relationships/commentsExtended",
    "http://schemas.microsoft.com/office/2016/09/relationships/commentsIds",
    "http://schemas.microsoft.com/office/2018/08/relationships/commentsExtensible",
    "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing",
    "http://schemas.microsoft.com/office/2011/relationships/chartStyle",
    "http://schemas.microsoft.com/office/2011/relationships/chartColorStyle",
    "http://schemas.microsoft.com/office/2014/relationships/chartEx",
];
const BINARY_DEPENDENCIES: &[&str] = &["image", "thumbnail", "font"];

/// Word-namespace descendants outside property containers.
fn inline_words(node: &XmlElement) -> Vec<&XmlElement> {
    let mut result = Vec::new();
    fn visit<'a>(current: &'a XmlElement, out: &mut Vec<&'a XmlElement>) {
        for child in &current.children {
            if !any_word(child) || PROPERTY_CONTAINERS.contains(&child.local_name.as_str()) {
                continue;
            }
            out.push(child);
            visit(child, out);
        }
    }
    visit(node, &mut result);
    result
}

/// A legacy VML horizontal rule is an opaque, text-free shape preserved verbatim.
fn is_horizontal_rule_pict(node: &XmlElement) -> bool {
    if !is_word(node, "pict") || node.children.len() != 1 {
        return false;
    }
    let shape = &node.children[0];
    if shape.namespace != VML || !(shape.local_name == "rect" || shape.local_name == "shape") {
        return false;
    }
    let hr = xml_attribute(shape, "hr", OFFICE);
    if !hr.is_some_and(|h| ["t", "true", "1", "on"].contains(&h.to_lowercase().as_str())) {
        return false;
    }
    xml_descendants(node).iter().all(|n| ws_only(&n.text) && n.local_name != "imagedata" && n.local_name != "textbox")
}
fn safe_horizontal_rules(root: &XmlElement) -> Vec<usize> {
    xml_descendants(root).into_iter().filter(|n| is_word(n, "pict") && is_horizontal_rule_pict(n)).map(|n| n.start).collect()
}

fn has_story_review_state(root: &XmlElement) -> bool {
    xml_descendants(root).iter().any(|n| any_word(n) && (["ins", "del", "moveFrom", "moveTo", "commentRangeStart", "commentReference"].contains(&n.local_name.as_str()) || n.local_name.ends_with("PrChange")))
}

fn whole_number(value: Option<&str>) -> bool {
    value.is_some_and(|v| v == "0" || (digits(v) && !v.starts_with('0') && v.len() <= 10))
}

fn unsupported_properties(container: &XmlElement) -> Option<String> {
    let mut seen = HashSet::new();
    if EDITED_PROPERTY_CONTAINERS.contains(&container.local_name.as_str()) {
        for child in &container.children {
            let key = format!("{}|{}", child.namespace, child.local_name);
            if !seen.insert(key) && !(any_word(child) && REPEATABLE_PROPERTIES.contains(&child.local_name.as_str())) {
                return Some(container.name.clone());
            }
        }
    }
    for node in xml_descendants(container) {
        if !ws_only(&node.text) || (node.start != container.start && any_word(node) && (PROPERTY_REVISIONS.contains(&node.local_name.as_str()) || HIDDEN_TEXT.contains(&node.local_name.as_str()))) {
            return Some(node.name.clone());
        }
    }
    None
}

fn table_span(row: &XmlElement) -> Option<u64> {
    let grid = |name: &str| val(word_child(word_child(Some(row), "trPr"), name));
    let mut span = 0u64;
    let cells: Vec<Option<&str>> = row.children.iter().filter(|n| is_word(n, "tc")).map(|c| Some(val(word_child(word_child(Some(c), "tcPr"), "gridSpan")).unwrap_or("1"))).collect();
    for amount in [grid("gridBefore"), grid("gridAfter")].into_iter().chain(cells) {
        let Some(a) = amount else { continue };
        if !whole_number(Some(a)) {
            return None;
        }
        span += a.parse::<u64>().unwrap_or(0);
    }
    Some(span)
}

fn ignorable_list(value: &str) -> bool {
    let parts: Vec<&str> = value.split([' ', '\t', '\r', '\n']).collect();
    !value.is_empty() && !value.starts_with(char::is_whitespace) && !value.ends_with(char::is_whitespace)
        && parts.iter().filter(|p| !p.is_empty()).all(|p| crate::xml::valid_name(p) && !p.contains(':'))
}

/// The first unsupported markup outside the locked parts, by element name.
fn unsupported_markup(state: &State) -> Result<Option<String>> {
    let shown = editable_root(state)?;
    let safe = safe_drawings(state, &shown)?;
    if let Some((_, name)) = markup_problems(&shown, &safe).into_iter().next() {
        return Ok(Some(name));
    }
    // Fields pair up across the whole body, in and out of the locked parts.
    let fields = if state.locks.is_empty() { scan_docx_fields(&shown) } else { scan_docx_fields(&parse_xml(&state.source)?) };
    Ok(fields.problem.map(|_| "w:fldChar".into()))
}

/// Everything outside the text-editing subset: where it starts, and the
/// element that has it (a child that may not be there is named by its parent).
fn markup_problems(root: &XmlElement, safe: &[usize]) -> Vec<(usize, String)> {
    let mut problems: Vec<(usize, String)> = Vec::new();
    let mut bookmark_starts: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut bookmark_ends: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let skipped: HashSet<usize> = safe.iter().copied().collect();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if (is_word(node, "drawing") || is_word(node, "pict")) && skipped.contains(&node.start) {
            continue;
        }
        if any_word(node) && PROPERTY_CONTAINERS.contains(&node.local_name.as_str()) && node.start != root.start {
            if let Some(p) = unsupported_properties(node) {
                problems.push((node.start, p));
            }
            continue;
        }
        let local = node.local_name.as_str();
        let mut bad = |at: usize| problems.push((at, node.name.clone()));
        if is_word(node, "bookmarkStart") || is_word(node, "bookmarkEnd") {
            let id = own(Some(node), "id");
            let id_ok = id.is_some_and(|i| {
                let d = i.strip_prefix('-').unwrap_or(i);
                digits(d) && d.len() <= 10
            });
            let seen = if local == "bookmarkStart" { &mut bookmark_starts } else { &mut bookmark_ends };
            if !id_ok || seen.contains_key(id.unwrap()) || (local == "bookmarkStart" && own(Some(node), "name").is_none()) {
                bad(node.start);
                continue;
            }
            seen.insert(id.unwrap().to_string(), (node.start, node.name.clone()));
        }
        let Some(allowed_attrs) = allowed_attributes(local).filter(|_| any_word(node)) else {
            bad(node.start);
            continue;
        };
        if (local == "proofErr" || local == "lastRenderedPageBreak") && !valid_derived_marker(node)
            || local == "br" && (!matches!(own(Some(node), "type"), None | Some("page" | "textWrapping" | "column")) || !matches!(own(Some(node), "clear"), None | Some("none" | "left" | "right" | "all")))
            || local == "fldChar" && !["begin", "separate", "end"].contains(&own(Some(node), "fldCharType").unwrap_or(""))
        {
            bad(node.start);
            continue;
        }
        let allowed = allowed_children(local).unwrap_or(&[]);
        let fits = |c: &XmlElement| any_word(c) && c.namespace == node.namespace && allowed.contains(&c.local_name.as_str());
        for child in node.children.iter().filter(|c| !fits(c)) {
            bad(child.start);
        }
        for child in node.children.iter().rev().filter(|c| fits(c)) {
            stack.push(child);
        }
        let text_node = ["t", "delText", "instrText"].contains(&local);
        let stray_text = !text_node && !ws_only(&node.text);
        let bad_attr = node.attributes.iter().any(|a| {
            a.namespace != XMLNS_NAMESPACE
                && !(text_node && a.namespace == XML_NAMESPACE && a.local_name == "space" && (a.value == "default" || a.value == "preserve"))
                && !(a.namespace == node.namespace && allowed_attrs.contains(&a.local_name.as_str()))
                && !(["p", "r", "tr"].contains(&local) && a.namespace == node.namespace && a.local_name.starts_with("rsid") && a.local_name[4..].bytes().all(|b| b.is_ascii_alphabetic()))
                && !(local == "hyperlink" && (a.namespace == R || a.namespace == R_STRICT) && a.local_name == "id")
                && !(local == "document" && a.namespace == MC && a.local_name == "Ignorable" && ignorable_list(&a.value))
                && !(["p", "tr"].contains(&local) && a.namespace == W14 && (a.local_name == "paraId" || a.local_name == "textId") && a.value.len() == 8 && a.value.bytes().all(|b| b.is_ascii_hexdigit()))
        });
        // The order of what may be here, whatever else is.
        let names: Vec<&str> = node.children.iter().filter(|c| fits(c)).map(|c| c.local_name.as_str()).collect();
        let props = format!("{local}Pr");
        let structure_bad = (local == "document" && names != ["body"])
            || (local == "body" && (names.iter().filter(|n| **n == "sectPr").count() > 1 || (names.contains(&"sectPr") && names.last() != Some(&"sectPr"))))
            || ((local == "p" || local == "r") && (names.iter().filter(|n| **n == props).count() > 1 || (names.contains(&props.as_str()) && names[0] != props)));
        let comment_bad = local == "r" && names.contains(&"commentReference") && (names.contains(&"t") || names.iter().filter(|n| **n == "commentReference").count() != 1);
        let mut table_bad = false;
        if local == "tbl" {
            let rows: Vec<&XmlElement> = node.children.iter().filter(|n| is_word(n, "tr")).collect();
            // Rows must cover the declared grid; an empty tblGrid means every row covers the same span.
            let declared = word_child(Some(node), "tblGrid").map_or(0, |g| g.children.iter().filter(|n| is_word(n, "gridCol")).count() as u64);
            let columns = if declared > 0 { declared } else { rows.first().and_then(|r| table_span(r)).unwrap_or(0) };
            // The format requires w:tblPr then w:tblGrid, and Word always writes both, but other
            // tools leave either out. Each may appear once, in that order, before the rows; a
            // missing grid is worked out from the cells (display::table_layout).
            let once_at = |name: &str, at: usize| names.iter().filter(|n| **n == name).count() <= 1 && names.iter().position(|n| *n == name).is_none_or(|i| i == at);
            let heads_ok = once_at("tblPr", 0) && once_at("tblGrid", usize::from(names.first() == Some(&"tblPr")));
            table_bad = columns == 0 || columns > 63 || rows.is_empty() || rows.len() > 1000 || rows.len() as u64 * columns > 20000 || !heads_ok || rows.iter().any(|r| table_span(r) != Some(columns));
        }
        let row_bad = local == "tr" && (!names.contains(&"tc") || names[names.iter().position(|n| *n == "tc").unwrap()..].iter().any(|n| *n != "tc"));
        let cell_bad = local == "tc" && (!names.contains(&"p") || names.last() != Some(&"p") || names.iter().filter(|n| **n == "tcPr").count() > 1 || (names.contains(&"tcPr") && names[0] != "tcPr"));
        if stray_text || bad_attr || structure_bad || comment_bad || table_bad || row_bad || cell_bad {
            bad(node.start);
        }
    }
    for (id, (start, name)) in &bookmark_starts {
        if bookmark_ends.get(id).is_none_or(|(end, _)| end <= start) {
            problems.push((*start, name.clone()));
        }
    }
    for (id, (start, name)) in &bookmark_ends {
        if bookmark_starts.get(id).is_none_or(|(s, _)| start <= s) {
            problems.push((*start, name.clone()));
        }
    }
    problems
}

/// Numbered paragraphs whose list this reader cannot count. One that turns
/// its style's numbering off is in no list.
fn unresolved_numbering(state: &State, root: &XmlElement) -> Result<Vec<usize>> {
    let numbering = inspect_docx_numbering(state)?;
    if numbering.problem.is_some() {
        return Ok(Vec::new());
    }
    let unresolved = |n: &XmlElement| {
        let definition = numbering.definitions.iter().find(|(id, _)| Some(id.as_str()) == val(word_child(Some(n), "numId")));
        let ilvl = val(word_child(Some(n), "ilvl")).unwrap_or("0");
        definition.is_none() || !(ilvl.len() == 1 && digits(ilvl)) || !definition.unwrap().1.contains_key(&ilvl.parse::<u32>().unwrap_or(99))
    };
    Ok(xml_descendants(root).into_iter().filter(|n| is_word(n, "numPr") && !no_list(n) && unresolved(n)).map(|n| n.start).collect())
}

fn safe_drawings(state: &State, root: &XmlElement) -> Result<Vec<usize>> {
    let media = inspect_docx_images(state)?;
    let mut safe: Vec<usize> = if media.problem.is_some() { vec![] } else { media.images.iter().map(|i| i.drawing_start).collect() };
    safe.extend(safe_horizontal_rules(root));
    Ok(safe)
}

/// Word's neighbor rules, within the body or one table cell: contextual
/// spacing between paragraphs of one style, and one shared box for
/// neighbors with the same borders, shading and indents.
fn join_neighbors(paragraphs: &mut [Paragraph], blocks: &[Block], tables: &[Table]) {
    let index: HashMap<&str, usize> = paragraphs.iter().enumerate().map(|(i, p)| (p.id.as_str(), i)).collect();
    let mut runs: Vec<Vec<usize>> = Vec::new();
    let mut current = Vec::new();
    for block in blocks {
        match block {
            Block::Paragraph(id) => current.extend(index.get(id.as_str()).copied()),
            Block::Table(_) => runs.push(std::mem::take(&mut current)),
        }
    }
    runs.push(current);
    for cell in tables.iter().flat_map(|t| t.rows.iter().flat_map(|r| r.cells.iter())) {
        runs.push(cell.paragraph_ids.iter().filter_map(|id| index.get(id.as_str()).copied()).collect());
    }
    for run in runs {
        for pair in run.windows(2) {
            let (a, b) = (&paragraphs[pair[0]], &paragraphs[pair[1]]);
            let same_style = a.style_id == b.style_id;
            let drop_after = same_style && a.display.contextual_spacing;
            let drop_before = same_style && b.display.contextual_spacing;
            let (da, db) = (&a.display, &b.display);
            let joins = (!da.borders.is_empty() || da.shading.is_some()) && da.borders == db.borders && da.shading == db.shading && da.indent == db.indent;
            paragraphs[pair[0]].display.drop_after |= drop_after;
            paragraphs[pair[1]].display.drop_before |= drop_before;
            paragraphs[pair[0]].display.joins_next |= joins;
            paragraphs[pair[1]].display.joins_previous |= joins;
        }
    }
}

/// The page breaks of a file that is read-only or has locked parts, in the
/// paragraphs the snapshot shows and over the runs it reads (`runs_once`), with offsets in their
/// text. A break in a text box's paragraph is left out, as Word ignores it.
fn shown_page_breaks(state: &mut State, root: &XmlElement, drawings: Option<&drawing::Drawings>) -> Vec<PageBreakInfo> {
    let all = xml_descendants(root);
    // Text boxes, and the copies a file keeps for other readers.
    let boxes: Vec<(usize, usize)> = all.iter().filter(|n| is_word(n, "txbxContent") || (n.local_name == "Fallback" && n.namespace == MC)).map(|n| (n.start, n.end)).collect();
    let mut out = Vec::new();
    for p in all.iter().filter(|n| is_word(n, "p")) {
        if drawings.is_some_and(|d| d.skips(p.start)) || boxes.iter().any(|(a, b)| p.start > *a && p.start < *b) {
            continue;
        }
        let Some(paragraph_id) = state.identities.get(&p.start).cloned() else { continue };
        let mut offset = 0usize;
        for run in runs_once(p) {
            let mut local = 0usize;
            for child in &run.children {
                if !(is_word(child, "br") && xml_attribute(child, "type", &child.namespace) == Some("page")) {
                    let length = docx_inline_text(child, false).len();
                    offset += length;
                    local += length;
                    continue;
                }
                for start in [child.start, run.start] {
                    state.ensure_identity(start, if start == child.start { "page-break~" } else { "r~" });
                }
                out.push(PageBreakInfo {
                    id: state.identities[&child.start].clone(),
                    paragraph_id: paragraph_id.clone(),
                    run_id: state.identities[&run.start].clone(),
                    offset,
                    node_start: child.start,
                    node_end: child.end,
                    run_start: run.start,
                    local_offset: local,
                });
                if out.len() >= 2000 {
                    return out;
                }
            }
        }
    }
    out
}

/// Body blocks in order, with content controls and custom XML unwrapped.
/// The blocks in those are locked: only shown.
fn display_blocks(container: &XmlElement) -> Vec<&XmlElement> {
    let mut out = Vec::new();
    for n in &container.children {
        if is_word(n, "p") || is_word(n, "tbl") {
            out.push(n);
        } else if is_word(n, "sdt") {
            if let Some(content) = word_child(Some(n), "sdtContent") {
                out.extend(display_blocks(content));
            }
        } else if is_word(n, "customXml") {
            out.extend(display_blocks(n));
        }
    }
    out
}

/// A table and, after it, the tables in its cells, depth first. A cell that
/// holds more than paragraphs lists its blocks in order; its `paragraph_ids`
/// stay its own paragraphs, as the editing paths read them.
fn read_table(table: &XmlElement, state: &State, layouts: &HashMap<usize, display::TableLayout>, paragraph_ids: &HashMap<usize, String>, out: &mut Vec<Table>) {
    let layout = layouts.get(&table.start);
    let id = |n: &XmlElement| state.identities.get(&n.start).cloned().unwrap_or_default();
    let mut nested: Vec<&XmlElement> = Vec::new();
    let rows = table
        .children
        .iter()
        .filter(|n| is_word(n, "tr"))
        .enumerate()
        .map(|(r, row)| TableRow {
            cells: row
                .children
                .iter()
                .filter(|n| is_word(n, "tc"))
                .enumerate()
                .map(|(c, cell)| {
                    let inner = display_blocks(cell);
                    let blocks = if holds_more_than_paragraphs(cell) {
                        nested.extend(inner.iter().copied().filter(|n| is_word(n, "tbl")));
                        inner.iter().map(|n| if is_word(n, "tbl") { Block::Table(id(n)) } else { Block::Paragraph(paragraph_ids.get(&n.start).cloned().unwrap_or_default()) }).collect()
                    } else {
                        Vec::new()
                    };
                    TableCell {
                        paragraph_ids: cell.children.iter().filter(|n| is_word(n, "p")).filter_map(|p| paragraph_ids.get(&p.start).cloned()).collect(),
                        blocks,
                        display: layout.and_then(|l| l.cells.get(r)).and_then(|row| row.get(c)).map(|(d, _, _)| d.clone()).unwrap_or_default(),
                    }
                })
                .collect(),
        })
        .collect();
    out.push(Table { id: id(table), rows, locked: state.locks.holds(table.start), display: layout.map(|l| l.table.clone()).unwrap_or_default() });
    for inner in nested {
        read_table(inner, state, layouts, paragraph_ids, out);
    }
}

/// Whether a cell shows a nested table, or paragraphs in a content control.
pub(crate) fn holds_more_than_paragraphs(cell: &XmlElement) -> bool {
    display_blocks(cell).len() != cell.children.iter().filter(|n| is_word(n, "p")).count()
}

fn snapshot(mut state: State, diagnostics: Vec<Diagnostic>, metadata: BTreeMap<String, String>, revision: u64) -> Result<DocxDocument> {
    let root = parse_xml(&state.source)?;
    index_docx_identities(&mut state)?;
    let editable = !diagnostics.iter().any(|d| d.severity == Severity::Warning);
    let locks = Arc::clone(&state.locks);
    let revisions = inspect_docx_revisions(&state)?;
    let hyperlinks = if locks.is_empty() { inspect_docx_hyperlinks(&mut state)? } else { shown_docx_hyperlinks(&mut state, &root)? };
    let mut page_breaks = inspect_docx_page_breaks(&mut state)?;
    let fields = scan_docx_fields(&root);
    let numbering = inspect_docx_numbering(&state)?.definitions;
    let resolver = StyleResolver::new(&state)?;
    // Pictures, and the floating objects and pictures outside the editable
    // subset (drawing.rs). Those are display only.
    let inspected = inspect_docx_images(&state)?;
    let drawings = if shows_drawings(&state, &root, &inspected) { Some(drawing::read_drawings(&state, &root, resolver.theme(), &inspected.images)?) } else { None };
    // The strict reader leaves out the breaks in locked parts, and reads none
    // when it finds one it cannot edit. They are still shown, as the
    // paragraphs below read their runs. Display only.
    if page_breaks.problem.is_some() || !locks.is_empty() {
        page_breaks.breaks = shown_page_breaks(&mut state, &root, drawings.as_ref());
    }
    let revision_for_run = |r: &XmlElement| revisions.ranges.iter().find(|range| r.start > range.node.start && r.end < range.node.end);
    let mut list_counts: HashMap<String, BTreeMap<u32, u32>> = HashMap::new();
    let mut paragraphs: Vec<Paragraph> = Vec::new();
    let mut para_starts: Vec<(usize, String)> = Vec::new();
    let mut paragraph_ids: HashMap<usize, String> = HashMap::new();
    let mut edit_index = EditIndex::default();
    // Display-only looks (display.rs): never written back.
    let lists = display::ListDisplay::read(&state, &resolver);
    let mut list_counter = display::ListCounter::default();
    let note_marks = notes::NoteMarks::read(&state, &root);
    // Each paragraph's shown runs: node start and end, and the run's byte offset in the text.
    let mut run_spans: HashMap<String, Vec<(usize, usize, usize)>> = HashMap::new();
    let all_tables: Vec<&XmlElement> = xml_descendants(&root).into_iter().filter(|n| is_word(n, "tbl")).collect();
    let table_layouts: HashMap<usize, display::TableLayout> = all_tables.iter().map(|t| (t.start, display::table_layout(&resolver, t))).collect();
    // The table-style paragraph and run layers of each paragraph in a cell, innermost table last.
    let mut cell_layers: HashMap<usize, (Vec<&XmlElement>, Vec<&XmlElement>)> = HashMap::new();
    for table in &all_tables {
        let layout = &table_layouts[&table.start];
        for (row, cells) in table.children.iter().filter(|n| is_word(n, "tr")).zip(&layout.cells) {
            for (cell, (_, paragraph_layers, run_layers)) in row.children.iter().filter(|n| is_word(n, "tc")).zip(cells) {
                for p in cell.children.iter().filter(|n| is_word(n, "p")) {
                    cell_layers.insert(p.start, (paragraph_layers.clone(), run_layers.clone()));
                }
            }
        }
    }
    // The copy of a text box Word wrote for other readers is not shown.
    for p in xml_descendants(&root).into_iter().filter(|n| is_word(n, "p") && !drawings.as_ref().is_some_and(|d| d.skips(n.start))) {
        let paragraph_index = paragraphs.len();
        let paragraph_id_own = state.identities.get(&p.start).cloned().unwrap_or_default();
        let ppr = word_child(Some(p), "pPr");
        let style_id = val(word_child(ppr, "pStyle")).map(str::to_string);
        let in_cell = cell_layers.get(&p.start);
        let table_paragraph: &[&XmlElement] = in_cell.map_or(&[], |c| c.0.as_slice());
        let table_run: &[&XmlElement] = in_cell.map_or(&[], |c| c.1.as_slice());
        let inherited = if in_cell.is_some() { resolver.paragraph_in_table(style_id.as_deref(), table_paragraph) } else { resolver.paragraph(style_id.as_deref()) };
        let pending_paragraph = revisions.ranges.iter().any(|r| r.paragraph_start == p.start);
        let all_runs: Vec<&XmlElement> = runs_once(p);
        let mut read_run = |state: &mut State, r: &XmlElement, run_index: usize, original: bool| -> Run {
            state.ensure_identity(r.start, "r~");
            let id = state.identities[&r.start].clone();
            let text_node = word_child(Some(r), "t");
            let tracked = revision_for_run(r).is_some();
            let hyperlink = hyperlinks.links.iter().find(|l| l.run_ids.contains(&id));
            let text = docx_inline_text(r, original);
            // Per-run lock: typeable only when the visible text is exactly one text node.
            let texts: Vec<&XmlElement> = r.children.iter().filter(|n| is_word(n, "t")).collect();
            let source_text = if cached_text_run(r) { Some(texts.iter().map(|n| n.text.as_str()).collect::<String>()) } else if texts.len() == 1 { Some(texts[0].text.clone()) } else { None };
            let text_editable = text_node.is_some() && Some(&text) == source_text.as_ref() && !fields.runs.contains(&r.start);
            let props = word_child(Some(r), "rPr");
            let style = read_docx_run_style(props);
            let (resolved, font_rule) = resolver.run_with_font_rule(table_run, style_id.as_deref(), val(word_child(props, "rStyle")), &style, props, &text);
            let mut display = display::run_display(&resolver, table_run, style_id.as_deref(), val(word_child(props, "rStyle")), props);
            display.note_mark = note_marks.mark_in(r);
            let run_breaks: Vec<&PageBreakInfo> = page_breaks.breaks.iter().filter(|b| b.run_start == r.start).collect();
            let typeable = text_editable && !tracked && !original && !pending_paragraph && !locks.holds(r.start);
            if typeable {
                let t = text_node.unwrap();
                let break_after_text = run_breaks.iter().map(|b| b.node_start > t.start).collect();
                edit_index.run_nodes.insert(
                    id.clone(),
                    TextNode {
                        start: t.start,
                        start_tag_end: t.start_tag_end,
                        end: t.end,
                        name: t.name.clone(),
                        text: text.clone(),
                        base_para_idx: paragraph_index,
                        paragraph_id: paragraph_id_own.clone(),
                        run_index,
                        cache_split: None,
                        font_rule,
                        break_after_text,
                    },
                );
            }
            Run {
                display,
                can_edit: editable && typeable,
                hyperlink_id: hyperlink.map(|h| h.id.clone()),
                target: hyperlink.map(|h| h.target.clone()),
                page_breaks: run_breaks.into_iter().map(|b| RunPageBreak { id: b.id.clone(), offset: b.local_offset }).collect(),
                id,
                text,
                style,
                resolved_style: Some(resolved),
            }
        };
        let shown_runs: Vec<&XmlElement> = all_runs.iter().copied().filter(|r| revision_for_run(r).is_none_or(|x| x.revision.kind != RevisionKind::Deletion)).collect();
        let runs: Vec<Run> = shown_runs.iter().enumerate().map(|(i, r)| read_run(&mut state, r, i, false)).collect();
        let original_runs: Option<Vec<Run>> = if revisions.problem.is_some() {
            None
        } else {
            Some(all_runs.iter().filter(|r| revision_for_run(r).is_none_or(|x| x.revision.kind != RevisionKind::Insertion)).enumerate().map(|(i, r)| read_run(&mut state, r, i, true)).collect())
        };
        if editable {
            let derived = collect_paragraph_derived(&state, p, &mut edit_index.run_nodes)?;
            if !derived.is_empty() {
                edit_index.derived_by_para.insert(paragraph_index, derived);
            }
        }
        let spacing = word_child(ppr, "spacing");
        let num_pr = word_child(ppr, "numPr");
        let num_id = val(word_child(num_pr, "numId"));
        let ilvl = val(word_child(num_pr, "ilvl"));
        let list_level: u32 = ilvl.filter(|v| v.len() == 1 && digits(v)).and_then(|v| v.parse().ok()).unwrap_or(0);
        let definition = num_id.and_then(|n| numbering.iter().find(|(id, _)| id.as_str() == n).map(|(id, levels)| (id.clone(), levels)));
        let level = definition.as_ref().and_then(|(_, levels)| levels.get(&list_level).copied());
        let mut list_number = None;
        if let (Some((def_id, levels)), Some(level)) = (&definition, level) {
            let counters = list_counts.entry(def_id.clone()).or_default();
            let number = counters.get(&list_level).map_or(level.start, |c| c + 1);
            counters.insert(list_level, number);
            list_number = Some(number);
            // Deeper counters restart under a new shallower item unless lvlRestart says otherwise.
            let deeper: Vec<u32> = counters.keys().copied().filter(|d| *d > list_level).collect();
            for d in deeper {
                let restart = levels.get(&d).and_then(|l| l.restart);
                if restart.is_none_or(|r| r > list_level) {
                    counters.remove(&d);
                }
            }
        }
        let style_chain = resolver.style_chain("paragraph", style_id.as_deref().or(resolver.default_paragraph_id()));
        let list = display::paragraph_numbering(ppr, &style_chain);
        let mut display_layers = resolver.paragraph_layers(style_id.as_deref(), table_paragraph);
        if let Some(properties) = list.as_ref().and_then(|(num, level)| lists.level(num, *level)).and_then(|l| l.properties.as_ref()) {
            display_layers.push(properties);
        }
        display_layers.extend(ppr);
        let mut paragraph_display = display::paragraph_display(&display_layers, resolver.theme());
        paragraph_display.marker = list.and_then(|(num, level)| list_counter.next(&lists, &num, level, word_child(ppr, "rPr")));
        let spacing_number = |name: &str, divisor: f64| own(spacing, name).filter(|t| digits(t)).and_then(|t| t.parse::<f64>().ok()).map(|v| v / divisor);
        let rule = own(spacing, "lineRule");
        let id = paragraph_id_own;
        paragraph_ids.insert(p.start, id.clone());
        para_starts.push((p.start, id.clone()));
        let mut offset = 0;
        let spans = shown_runs.iter().zip(&runs).map(|(node, run)| {
            let span = (node.start, node.end, offset);
            offset += run.text.len();
            span
        });
        run_spans.insert(id.clone(), spans.collect());
        paragraphs.push(Paragraph {
            text: runs.iter().map(|r| r.text.as_str()).collect(),
            style_id: style_id.clone(),
            alignment: val(word_child(ppr, "jc")).map(str::to_string).or(inherited.alignment.flatten()),
            spacing_before_points: spacing_number("before", 20.0).or(inherited.spacing_before_points.flatten()),
            spacing_after_points: spacing_number("after", 20.0).or(inherited.spacing_after_points.flatten()),
            line_spacing_multiple: if spacing.is_none() || rule.is_none() || rule == Some("auto") { spacing_number("line", 240.0).or(inherited.line_spacing_multiple.flatten()) } else { None },
            list_kind: level.map(|l| l.kind),
            list_level: level.map(|_| list_level),
            list_number: if level.is_some_and(|l| l.kind == ListKind::Numbered) { list_number } else { None },
            original_text: original_runs.as_ref().map(|r| r.iter().map(|x| x.text.as_str()).collect()),
            original_runs,
            revision_ids: revisions.ranges.iter().filter(|r| r.paragraph_start == p.start).map(|r| r.revision.id.clone()).collect(),
            runs,
            id,
            locked: locks.holds(p.start),
            display: paragraph_display,
        });
    }
    let body = word_child(Some(&root), "body").expect("body");
    // Content controls (a table of contents, a cover page) hold body blocks too.
    let body_blocks = display_blocks(body);
    // Tables in text boxes are drawn in their box.
    let floats = drawings.as_ref().map_or(vec![], |d| d.floats.clone());
    let box_tables: HashSet<&str> = floats.iter().flat_map(|f| &f.shapes).flat_map(|s| s.text.iter().flat_map(|t| &t.blocks)).filter_map(|b| if let Block::Table(id) = b { Some(id.as_str()) } else { None }).collect();
    // Body tables and text boxes' tables, each followed by the tables nested
    // in its cells.
    let mut tables: Vec<Table> = Vec::new();
    for table in body_blocks
        .iter()
        .filter(|n| is_word(n, "tbl"))
        .chain(all_tables.iter().filter(|t| state.identities.get(&t.start).is_some_and(|id| box_tables.contains(id.as_str()))))
    {
        read_table(table, &state, &table_layouts, &paragraph_ids, &mut tables);
    }
    // Where each of the body's own tables is in `tables`, for the edit index.
    let mut table_index: HashMap<usize, usize> = HashMap::new();
    if editable {
        let places: HashMap<&str, usize> = tables.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
        table_index = body.children.iter().filter(|n| is_word(n, "tbl")).filter_map(|t| Some((t.start, *places.get(state.identities.get(&t.start)?.as_str())?))).collect();
        for table in body.children.iter().filter(|n| is_word(n, "tbl")) {
            if let (Some(layout), Some(&t_idx)) = (table_layouts.get(&table.start), table_index.get(&table.start)) {
                for (r_idx, cells) in layout.cells.iter().enumerate() {
                    for (c_idx, (_, paragraph_layers, run_layers)) in cells.iter().enumerate() {
                        if !paragraph_layers.is_empty() || !run_layers.is_empty() {
                            edit_index.cell_style_layers.insert(
                                (t_idx, r_idx, c_idx),
                                (
                                    paragraph_layers.iter().map(|n| (*n).clone()).collect(),
                                    run_layers.iter().map(|n| (*n).clone()).collect(),
                                ),
                            );
                        }
                    }
                }
            }
        }
    }
    let blocks: Vec<Block> = body_blocks
        .iter()
        .filter_map(|n| {
            let id = state.identities.get(&n.start).cloned().unwrap_or_default();
            if is_word(n, "p") { Some(Block::Paragraph(id)) } else if is_word(n, "tbl") { Some(Block::Table(id)) } else { None }
        })
        .collect();
    join_neighbors(&mut paragraphs, &blocks, &tables);
    // Sections, headers and footers, for Page view (pages.rs): display only.
    let pages = pages::read_page_setup(&state, &root, &body_blocks, &resolver);
    drop(cell_layers);
    drop(table_layouts);
    // Notes sit after the body's paragraphs, in no block: the view draws them at the end.
    // Each shown run's span in the part, in order, to find the paragraph a note's mark is in.
    let mut spans: Vec<(usize, usize, &str, usize)> = Vec::new();
    if !note_marks.is_empty() {
        spans = run_spans.iter().flat_map(|(id, s)| s.iter().map(move |&(start, end, offset)| (start, end, id.as_str(), offset))).collect();
        spans.sort_unstable_by_key(|s| s.0);
    }
    let reference = |at: usize| {
        let span = spans.get(spans.partition_point(|s| s.0 < at).checked_sub(1)?)?;
        (at < span.1).then(|| NoteReference { paragraph_id: span.2.to_string(), run_id: state.identities.get(&span.0).cloned().unwrap_or_default(), offset: span.3 })
    };
    let (notes, note_paragraphs) = notes::read_notes(&state, &resolver, &note_marks, &reference);
    for (index, mark) in notes.iter().enumerate().filter_map(|(i, n)| Some((i, n.reference.as_ref()?))) {
        edit_index.notes_by_para.entry(mark.paragraph_id.clone()).or_default().push(index);
    }
    paragraphs.extend(note_paragraphs);
    // Where Word draws each inline picture: at its run, on the text's baseline.
    let inline_drawings: HashSet<usize> = xml_descendants(&root).into_iter().filter(|n| is_word(n, "drawing") && n.children.iter().any(|c| c.local_name == "inline")).map(|n| n.start).collect();
    let inline_location = |image: &InternalImage| -> Option<(usize, usize)> {
        if !inline_drawings.contains(&image.drawing_start) {
            return None;
        }
        run_spans
            .get(&image.paragraph_id)?
            .iter()
            .enumerate()
            .find(|(_, (start, end, _))| *start < image.drawing_start && image.drawing_start < *end)
            .map(|(r_idx, span)| (r_idx, span.2))
    };
    let comments = if revisions.problem.is_some() { inspect_docx_comments(&state)?.comments } else { inspect_docx_comments(&project_docx_revision_view(&state, true)?)?.comments };
    let images = match drawings {
        Some(drawings) => drawings.images,
        None => inspected.images,
    };
    let pictures: Vec<Picture> = images
        .iter()
        .enumerate()
        .map(|(img_idx, i)| {
            let loc = inline_location(i);
            if let Some((r_idx, _)) = loc {
                edit_index.inline_images_by_para.entry(i.paragraph_id.clone()).or_default().push((img_idx, r_idx));
            }
            Picture { id: i.id.clone(), paragraph_id: i.paragraph_id.clone(), width_points: i.width_points, height_points: i.height_points, alt_text: i.alt_text.clone(), content_type: i.content_type, inline_offset: loc.map(|(_, offset)| offset) }
        })
        .collect();
    for (link_idx, link) in hyperlinks.links.iter().enumerate() {
        edit_index.hyperlinks_by_para.entry(link.paragraph_id.clone()).or_default().push(link_idx);
    }
    for (pb_idx, pb) in page_breaks.breaks.iter().enumerate() {
        edit_index.page_breaks_by_para.entry(pb.paragraph_id.clone()).or_default().push(pb_idx);
    }
    if editable {
        let (body_ns, base_paras, total_derived_len_delta, total_layout_derived_len_delta) =
            collect_base_para_meta(&state, &root, &fields, &edit_index.derived_by_para, &para_starts, &table_index);
        edit_index.body_ns = body_ns;
        edit_index.base_paras = base_paras;
        edit_index.total_derived_len_delta = total_derived_len_delta;
        edit_index.total_layout_derived_len_delta = total_layout_derived_len_delta;
        edit_index.style_resolver = Some(Arc::new(resolver));
        edit_index.list_display = Some(Arc::new(lists));
        state.live_origins = (0..paragraphs.len()).map(LiveOrigin::Base).collect();
    } else {
        state.live_origins.clear();
    }
    state.edit_index = Arc::new(edit_index);
    state.pending_edits.clear();
    state.pending_invalidated.clear();
    state.structural_patches.clear();
    state.patched_run_locs.clear();
    state.all_derived_invalidated = DerivedInvalidation::None;
    state.base_matches_original = state.source.len() == state.original_source.len() && *state.source == *state.original_source;
    state.materialized_len = state.source.len();
    let doc = RichDocument {
        format: Format::Docx,
        text: paragraphs.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n"),
        original_text: if revisions.problem.is_some() { None } else { Some(paragraphs.iter().map(|p| p.original_text.clone().unwrap_or_default()).collect::<Vec<_>>().join("\n")) },
        revisions: revisions.ranges.iter().map(|r| r.revision.clone()).collect(),
        page_layout: docx_page_layout(&root),
        pages,
        comments,
        styles: read_docx_styles(&state)?,
        images: pictures,
        floats,
        hyperlinks: hyperlinks.links.iter().map(|l| Hyperlink { id: l.id.clone(), paragraph_id: l.paragraph_id.clone(), text: l.text.clone(), target: l.target.clone(), run_ids: l.run_ids.clone() }).collect(),
        page_breaks: page_breaks.breaks.iter().map(|b| PageBreak { id: b.id.clone(), paragraph_id: b.paragraph_id.clone(), run_id: b.run_id.clone(), offset: b.offset }).collect(),
        paragraphs,
        tables,
        blocks,
        notes,
        metadata,
        diagnostics,
        locked: state.locked_content.to_vec(),
        can_edit: editable,
        revision,
        modified: state.modified(),
    };
    Ok(DocxDocument { doc, state })
}

/// Full package preflight precedes exposure of text; no links or resources are fetched.
pub fn open_docx(input: &[u8], limits: ZipLimits) -> Result<DocxDocument> {
    let limits = resolve_zip_limits(limits)?;
    if input.len() > limits.max_archive_bytes {
        return Err(err("archive-limit", "DOCX exceeds the archive size limit."));
    }
    let original = input.to_vec();
    let entries = read_zip(&original, limits)?;
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    let name_set: HashSet<String> = names.iter().cloned().collect();
    let Some(manifest_part) = entries.iter().find(|e| e.name == "[Content_Types].xml") else {
        return Err(err("invalid-content-types", "DOCX content-types manifest is missing."));
    };
    let mut encodings: HashMap<String, XmlEncoding> = HashMap::new();
    let mut read_xml = |name: &str, bytes: &[u8]| -> Result<String> {
        let (text, encoding) = decode_docx_xml(bytes)?;
        if encoding != XmlEncoding::Utf8 {
            encodings.insert(name.to_string(), encoding);
        }
        Ok(text)
    };
    let manifest = parse_xml(&read_xml(&manifest_part.name, &manifest_part.data)?)?;
    let types = content_types(&manifest, &names)?;
    let type_of = |name: &str| types.iter().find(|(n, _)| n == name).map(|(_, t)| t.as_str());
    let mut roots: Vec<(String, XmlElement)> = Vec::new();
    let mut sources: HashMap<String, String> = HashMap::new();
    let (mut xml_characters, mut xml_nodes) = (0usize, 0usize);
    for part in entries.iter() {
        let kind = type_of(&part.name).unwrap_or("");
        let lower = part.name.to_lowercase();
        let k = kind.to_lowercase();
        if lower.ends_with(".xml") || lower.ends_with(".rels") || k.ends_with("+xml") || k.ends_with("/xml") {
            let source = read_xml(&part.name, &part.data)?;
            xml_characters += utf16_len(&source);
            if xml_characters > 16 * 1024 * 1024 {
                return Err(err("xml-limit", "DOCX exceeds the total XML size limit."));
            }
            let root = if part.name == "[Content_Types].xml" { manifest.clone() } else { parse_xml(&source)? };
            xml_nodes += xml_descendants(&root).len();
            if xml_nodes > 200_000 {
                return Err(err("xml-limit", "DOCX exceeds the total XML structure limit."));
            }
            sources.insert(part.name.clone(), source);
            roots.push((part.name.clone(), root));
        }
    }
    let root_of = |name: &str| roots.iter().find(|(n, _)| n == name).map(|(_, r)| r);
    let mut relationships: Vec<(String, Vec<Relationship>)> = Vec::new();
    for (name, root) in &roots {
        if name.ends_with(".rels") {
            relationships.push((relationship_source(name)?, parse_relationships(name, root, &name_set)?));
        }
    }
    let rels_of = |source: &str| relationships.iter().find(|(s, _)| s == source).map(|(_, r)| r);
    let main_relationships: Vec<&Relationship> = rels_of("").map_or(vec![], |r| r.iter().filter(|x| x.kind == format!("{R}/officeDocument") || x.kind == format!("{R_STRICT}/officeDocument")).collect());
    if main_relationships.len() != 1 || main_relationships[0].external {
        return Err(err("missing-document", "Package must have exactly one internal Word document relationship."));
    }
    let main_part = main_relationships[0].target.clone();
    if type_of(&main_part) != Some(MAIN_TYPE) {
        return Err(err("unsupported-document", "Only non-macro DOCX documents are supported."));
    }
    let (Some(source), Some(root)) = (sources.get(&main_part).cloned(), root_of(&main_part)) else {
        return Err(err("missing-document", "Word document body is missing or malformed."));
    };
    if !is_word(root, "document") || root.children.iter().filter(|n| is_word(n, "body")).count() != 1 {
        return Err(err("missing-document", "Word document body is missing or malformed."));
    }
    for (name, xml_root) in &roots {
        if name.ends_with(".rels") {
            continue;
        }
        let ids: HashSet<&str> = rels_of(name).map_or(HashSet::new(), |r| r.iter().map(|x| x.id.as_str()).collect());
        for node in xml_descendants(xml_root) {
            if node.attributes.iter().any(|a| (a.namespace == R || a.namespace == R_STRICT) && !ids.contains(a.value.as_str())) {
                return Err(err("invalid-relationships", &format!("Unresolved relationship reference in {name}.")));
            }
        }
    }
    let mut diagnostics = vec![Diagnostic::info(
        "limited-foundation",
        "Supported direct formatting, bounded style/theme display resolution, paragraphs, page properties and basic rectangular tables. No pagination or generic Word compatibility guarantee.",
    )];
    let entries = Arc::new(entries);
    let source_arc = Arc::new(source);
    let source_len = source_arc.len();
    let mut state = State {
        source: Arc::clone(&source_arc),
        identities: Arc::new(BTreeMap::new()),
        locks: Arc::default(),
        locked_content: Arc::default(),
        next_id: 0,
        entries,
        main_part: main_part.clone(),
        part_overrides: PartMap::default(),
        deleted_parts: BTreeSet::new(),
        next_image_id: None,
        next_revision_id: None,
        original: Arc::new(original),
        original_source: source_arc,
        edit_index: Arc::new(EditIndex::default()),
        original_run_nodes: Arc::new(HashMap::new()),
        pending_edits: BTreeMap::new(),
        pending_invalidated: BTreeSet::new(),
        structural_patches: BTreeMap::new(),
        live_origins: Vec::new(),
        patched_run_locs: HashMap::new(),
        all_derived_invalidated: DerivedInvalidation::None,
        base_matches_original: true,
        materialized_len: source_len,
        limits,
        encodings: Arc::new(HashMap::new()),
    };
    index_docx_identities(&mut state)?;
    find_locks(&mut state)?;
    let hyperlinks = inspect_docx_hyperlinks(&mut state)?;
    let page_breaks = inspect_docx_page_breaks(&mut state)?;
    let media = inspect_docx_images(&state)?;
    let main = |d: Diagnostic| d.with_part(main_part.clone());
    if let Some(unsupported) = unsupported_markup(&state)? {
        diagnostics.push(main(Diagnostic::warning("unsupported-markup", format!("Read-only: {unsupported} contains markup outside the safe text-editing subset."))));
    }
    if !state.locks.is_empty() && !xml_descendants(root).iter().any(|n| is_word(n, "p") && !state.locks.holds(n.start)) {
        diagnostics.push(main(Diagnostic::warning("unsupported-markup", "Read-only: nothing in this file is outside the parts this editor can only show.")));
    }
    if let Some(p) = media.problem {
        diagnostics.push(main(Diagnostic::warning("unsupported-image", format!("Read-only: {p}"))));
    }
    if let Some(p) = hyperlinks.problem {
        diagnostics.push(main(Diagnostic::warning("unsupported-hyperlink", format!("Read-only: {p}"))));
    }
    if let Some(p) = page_breaks.problem {
        diagnostics.push(main(Diagnostic::warning("unsupported-page-break", format!("Read-only: {p}"))));
    }
    for (name, kind) in &types {
        let k = kind.to_lowercase();
        let n = name.to_lowercase();
        let vba = n.split('/').next_back().is_some_and(|f| f.starts_with("vbaproject."));
        if k.contains("macro") || k.contains("vba") || k.contains("oleobject") || k.contains("digital-signature") || n.starts_with("_xmlsignatures/") || vba {
            diagnostics.push(Diagnostic::warning("active-or-signed-content", "Read-only: package contains executable, embedded or signed content.").with_part(name.clone()));
        }
    }
    // Only dependencies the editor never rewrites are eligible for edits.
    let mut safe_relationships: HashSet<String> = HashSet::new();
    for ns in [R, R_STRICT] {
        for kind in SAFE_OFFICE_DEPENDENCIES {
            safe_relationships.insert(format!("{ns}/{kind}"));
        }
    }
    for s in SAFE_EXTENSION_DEPENDENCIES {
        safe_relationships.insert(s.to_string());
    }
    safe_relationships.insert(format!("{REL}/metadata/core-properties"));
    safe_relationships.insert(format!("{REL}/metadata/thumbnail"));
    for (part, rels) in &relationships {
        for rel in rels {
            let kind = &rel.kind[rel.kind.rfind('/').map_or(0, |i| i + 1)..];
            // A hyperlink destination is preserved verbatim, never fetched.
            if rel.external && [R, R_STRICT].iter().any(|ns| rel.kind == format!("{ns}/hyperlink")) && preservable_docx_hyperlink_target(Some(&rel.target)) {
                continue;
            }
            // A linked picture is kept as a link, never fetched or shown.
            if rel.external && [R, R_STRICT].iter().any(|ns| rel.kind == format!("{ns}/image")) {
                continue;
            }
            // A chart keeps its numbers in a workbook of its own.
            let of_chart = || type_of(part).is_some_and(|t| t.contains("chart"));
            if !rel.external && kind == "package" && of_chart() {
                continue;
            }
            let part_name = if part.is_empty() { "_rels/.rels".to_string() } else { part.clone() };
            if rel.external || !safe_relationships.contains(&rel.kind) {
                diagnostics.push(
                    if rel.external {
                        Diagnostic::warning("external-relationship", "Read-only: package contains an external relationship; it was not fetched.")
                    } else {
                        Diagnostic::warning("unsupported-dependency", format!("Read-only: {kind} dependencies are not supported for safe editing."))
                    }
                    .with_part(part_name),
                );
            } else if !BINARY_DEPENDENCIES.contains(&kind) && root_of(&rel.target).is_none() {
                diagnostics.push(Diagnostic::warning("opaque-formatting-dependency", "Read-only: a formatting or settings dependency was not inspectable as declared XML.").with_part(rel.target.clone()));
            } else if (kind == "header" || kind == "footer") && root_of(&rel.target).is_some_and(has_story_review_state) {
                diagnostics.push(Diagnostic::warning("unsupported-revisions", format!("Read-only: the {kind} contains tracked changes or comment anchors that this editor cannot show.")).with_part(rel.target.clone()));
            }
        }
    }
    if relationships.iter().flat_map(|(_, r)| r).any(|r| !r.external && (r.kind.ends_with("/header") || r.kind.ends_with("/footer"))) {
        diagnostics.push(Diagnostic::info("unrendered-header-footer", "Headers and footers are preserved unchanged and shown in Page view, but are not edited or printed here."));
    }
    // Protection and tracked-revision settings are honored even without ranges.
    for (part, xml_root) in &roots {
        if xml_descendants(xml_root).iter().any(|n| any_word(n) && ["documentProtection", "writeProtection", "trackRevisions"].contains(&n.local_name.as_str())) {
            diagnostics.push(Diagnostic::warning("protected-or-review-document", "Read-only: document protection or tracked-revision settings require a fuller engine.").with_part(part.clone()));
        }
    }
    let mut metadata = BTreeMap::new();
    let core_rel = rels_of("").and_then(|r| r.iter().find(|x| x.kind == format!("{REL}/metadata/core-properties") && !x.external));
    if let Some(core) = core_rel.and_then(|c| root_of(&c.target)) {
        let namespaces = ["http://purl.org/dc/elements/1.1/", "http://purl.org/dc/terms/", "http://schemas.openxmlformats.org/package/2006/metadata/core-properties"];
        for node in &core.children {
            if namespaces.contains(&node.namespace.as_str()) && node.children.is_empty() {
                metadata.insert(node.local_name.clone(), node.text.clone());
            }
        }
    }
    state.encodings = Arc::new(encodings);
    index_docx_identities(&mut state)?;
    let revisions = inspect_docx_revisions(&state)?;
    if let Some(p) = revisions.problem {
        diagnostics.push(Diagnostic::warning("unsupported-revisions", format!("Read-only: {p}")));
    }
    let comment_problem = if revisions.problem.is_some() { inspect_docx_comments(&state)?.problem } else { inspect_docx_comments(&project_docx_revision_view(&state, true)?)?.problem };
    if let Some(p) = comment_problem {
        diagnostics.push(Diagnostic::warning("unsupported-comments", if p.starts_with("Read-only:") { p.to_string() } else { format!("Read-only: {p}") }));
    }
    let numbering = inspect_docx_numbering(&state)?;
    if numbering.problem.is_some() || !unresolved_numbering(&state, &editable_root(&state)?)?.is_empty() {
        diagnostics.push(Diagnostic::warning("unsupported-numbering", format!("Read-only: {}", numbering.problem.unwrap_or("Paragraph numbering is unresolved or outside the supported levels."))));
    }
    let document = snapshot(state, diagnostics, metadata, 0)?;
    let mut originals = HashMap::new();
    for (id, node) in &document.state.edit_index.run_nodes {
        if node.cache_split.is_none() {
            originals.insert(id.clone(), (node.text.clone(), document.state.source[node.start..node.end].to_string()));
        }
    }
    let mut document = document;
    document.state.original_run_nodes = Arc::new(originals);
    Ok(document)
}

fn collect_paragraph_derived(state: &State, paragraph: &XmlElement, run_nodes: &mut HashMap<String, TextNode>) -> Result<Vec<DerivedPatch>> {
    let nodes: Vec<&XmlElement> = xml_descendants(paragraph).into_iter().filter(|n| !state.locks.holds(n.start)).collect();
    if !nodes.iter().any(|n| is_word(n, "proofErr") || is_word(n, "lastRenderedPageBreak")) {
        return Ok(Vec::new());
    }
    let merged: Vec<&XmlElement> = nodes
        .iter()
        .copied()
        .filter(|n| is_word(n, "r") && cached_text_run(n) && n.children.iter().filter(|c| is_word(c, "t")).count() > 1)
        .collect();
    let merged_children: HashSet<usize> = merged.iter().flat_map(|r| r.children.iter().map(|c| c.start)).collect();
    let mut patches = Vec::new();
    for run in &merged {
        let texts: Vec<&XmlElement> = run.children.iter().filter(|n| is_word(n, "t")).collect();
        let first = texts[0];
        let opening = format!("<{}{}", first.name, &state.source[first.start + 1 + first.name.len()..first.start_tag_end]);
        let opening = match opening.strip_suffix("/>") {
            Some(o) => format!("{o}>"),
            None => opening,
        };
        let spaced = preserve_space(&opening);
        let mut prefix = String::new();
        let mut suffix = String::new();
        let mut seen_first = false;
        let mut contents = String::new();
        for node in &run.children {
            if node.start == first.start {
                seen_first = true;
                let joined: String = texts.iter().map(|t| t.text.as_str()).collect();
                contents.push_str(&format!("{spaced}{}</{}>", escape_xml_text(&joined)?, first.name));
            } else if !(is_word(node, "t") || is_word(node, "lastRenderedPageBreak")) {
                let piece = raw(state, node);
                contents.push_str(piece);
                if seen_first {
                    suffix.push_str(piece);
                } else {
                    prefix.push_str(piece);
                }
            }
        }
        let cache_split_run_id = state.identities.get(&run.start).filter(|id| run_nodes.contains_key(*id)).cloned();
        if let Some(ref rid) = cache_split_run_id
            && let Some(target) = run_nodes.get_mut(rid)
        {
            target.cache_split = Some(CacheSplitRun {
                run_start_tag_end: run.start_tag_end,
                run_end_tag_start: run.end_tag_start,
                prefix,
                suffix,
                first_open_preserved: spaced,
            });
        }
        patches.push(DerivedPatch {
            start: run.start_tag_end,
            end: run.end_tag_start,
            replacement: contents,
            cache_split_run_id,
            is_proof_err: false,
        });
    }
    for node in &nodes {
        if (is_word(node, "lastRenderedPageBreak") || is_word(node, "proofErr")) && !merged_children.contains(&node.start) {
            patches.push(DerivedPatch {
                start: node.start,
                end: node.end,
                replacement: String::new(),
                cache_split_run_id: None,
                is_proof_err: is_word(node, "proofErr"),
            });
        }
    }
    Ok(patches)
}

fn require_editable(document: &DocxDocument) -> Result<()> {
    if !document.can_edit {
        return Err(err("read-only", "This package cannot be safely edited by the current engine."));
    }
    Ok(())
}

struct PatchedRunUpdate {
    patch_key: usize,
    slot: usize,
    run_idx: usize,
    new_t_xml: String,
    new_t_open_len: usize,
}

struct PreparedTextEdits {
    newly_invalidated: BTreeSet<usize>,
    uninvalidate: BTreeSet<usize>,
    pending_updates: BTreeMap<String, Option<PendingRunEdit>>,
    patched_updates: Vec<PatchedRunUpdate>,
    next_materialized_len: usize,
    /// `(live_p_idx, run_idx, run_id, new_text, is_patched)`
    resolved: Vec<(usize, usize, String, String, bool)>,
}

impl DocxDocument {
    fn live_para_index(&self, paragraph_id: &str, hint: Option<usize>) -> Option<usize> {
        if let Some(h) = hint
            && self.doc.paragraphs.get(h).is_some_and(|p| p.id == paragraph_id)
        {
            return Some(h);
        }
        self.doc.paragraphs.iter().position(|p| p.id == paragraph_id)
    }

    /// Whether applying `edits` would newly strip paragraph proofing or
    /// pagination caches (`w:proofErr`, `w:lastRenderedPageBreak`).
    pub fn edits_invalidate_derived(&self, edits: &[TextEdit]) -> bool {
        if self.state.all_derived_invalidated == DerivedInvalidation::All {
            return false;
        }
        edits.iter().any(|e| {
            self.state.edit_index.run_nodes.get(&e.run_id).is_some_and(|node| {
                !self.state.is_base_para_patched(node.base_para_idx)
                    && self.state.edit_index.derived_by_para.contains_key(&node.base_para_idx)
                    && !self.state.pending_invalidated.contains(&node.base_para_idx)
            })
        })
    }

    /// Whether any edited run now holds a literal tab or line break inside
    /// its text, as some tools other than Word write. In-place edits refuse
    /// those characters, so undoing such an edit in place would fail: the
    /// editor takes the snapshot path for it instead.
    pub fn edits_touch_literal_breaks(&self, edits: &[TextEdit]) -> bool {
        edits.iter().any(|e| {
            if let Some(&(patch_key, slot, run_idx)) = self.state.patched_run_locs.get(&e.run_id)
                && let Some(pat_para) = self.state.structural_patches.get(&patch_key).and_then(|sp| sp.paragraphs.get(slot))
                && let Some(p_idx) = self.live_para_index(&pat_para.id, None)
            {
                return self.doc.paragraphs[p_idx].runs.get(run_idx).is_some_and(|run| run.text.contains(['\t', '\n']));
            }
            self.state.edit_index.run_nodes.get(&e.run_id).is_some_and(|node| {
                !self.state.is_base_para_patched(node.base_para_idx)
                    && self
                        .live_para_index(&node.paragraph_id, Some(node.base_para_idx))
                        .and_then(|p_idx| self.doc.paragraphs.get(p_idx))
                        .and_then(|p| p.runs.get(node.run_index))
                        .is_some_and(|run| run.text.contains(['\t', '\n']))
            })
        })
    }

    fn prepare_text_edits(&self, edits: &[TextEdit], uninvalidate: &[usize]) -> Result<Option<PreparedTextEdits>> {
        require_editable(self)?;
        let run_nodes = &self.state.edit_index.run_nodes;
        let para_map: Option<HashMap<&str, usize>> = if edits.len() > 1 {
            Some(self.doc.paragraphs.iter().enumerate().map(|(i, p)| (p.id.as_str(), i)).collect())
        } else {
            None
        };
        let lookup_para = |id: &str, hint: Option<usize>| -> Option<usize> {
            match &para_map {
                Some(map) => map.get(id).copied(),
                None => self.live_para_index(id, hint),
            }
        };

        // Validate run IDs (no duplicates, all live) and resolve live locations.
        let mut seen: Option<HashSet<&str>> = (edits.len() > 1).then(|| HashSet::with_capacity(edits.len()));
        enum Target<'a> {
            Base { live_p_idx: usize, node: &'a TextNode },
            Patched { live_p_idx: usize, patch_key: usize, slot: usize, run_idx: usize },
        }
        let mut targets: Vec<(Target<'_>, &TextEdit)> = Vec::with_capacity(edits.len());
        for e in edits {
            if let Some(ids) = &mut seen
                && !ids.insert(e.run_id.as_str())
            {
                return Err(err("invalid-edit", "Unknown or duplicate run ID."));
            }
            if let Some(&(patch_key, slot, run_idx)) = self.state.patched_run_locs.get(&e.run_id) {
                let pat_para = &self.state.structural_patches[&patch_key].paragraphs[slot];
                if pat_para.runs[run_idx].t_range.is_none() {
                    return Err(err("invalid-edit", "Unknown or duplicate run ID."));
                }
                let Some(live_p_idx) = lookup_para(&pat_para.id, None) else {
                    return Err(err("invalid-edit", "Unknown or duplicate run ID."));
                };
                targets.push((Target::Patched { live_p_idx, patch_key, slot, run_idx }, e));
            } else if let Some(node) = run_nodes.get(&e.run_id)
                && !self.state.is_base_para_patched(node.base_para_idx)
            {
                let Some(live_p_idx) = lookup_para(&node.paragraph_id, Some(node.base_para_idx)) else {
                    return Err(err("invalid-edit", "Unknown or duplicate run ID."));
                };
                targets.push((Target::Base { live_p_idx, node }, e));
            } else {
                return Err(err("invalid-edit", "Unknown or duplicate run ID."));
            }
        }

        let all_same = targets.iter().all(|(target, e)| {
            let (p_idx, r_idx) = match target {
                Target::Base { live_p_idx, node } => (*live_p_idx, node.run_index),
                Target::Patched { live_p_idx, run_idx, .. } => (*live_p_idx, *run_idx),
            };
            self.doc.paragraphs[p_idx].runs[r_idx].text == e.text
        });
        if all_same && uninvalidate.is_empty() {
            return Ok(None);
        }

        let mut next_len = self.state.materialized_len as isize;
        let mut newly_invalidated: BTreeSet<usize> = BTreeSet::new();
        let uninvalidate_candidates: BTreeSet<usize> = if self.state.all_derived_invalidated == DerivedInvalidation::All {
            BTreeSet::new()
        } else {
            uninvalidate
                .iter()
                .copied()
                .filter(|b| self.state.pending_invalidated.contains(b) && !self.state.is_base_para_patched(*b))
                .collect()
        };
        let mut pending_updates: BTreeMap<String, Option<PendingRunEdit>> = BTreeMap::new();
        let mut patched_updates: Vec<PatchedRunUpdate> = Vec::new();
        let mut resolved: Vec<(usize, usize, String, String, bool)> = Vec::with_capacity(edits.len());

        // Pass 1: newly invalidate derived caches on untouched base paragraphs.
        if self.state.all_derived_invalidated != DerivedInvalidation::All {
            for (target, _) in &targets {
                let Target::Base { node, .. } = target else { continue };
                let b = node.base_para_idx;
                if !uninvalidate_candidates.contains(&b)
                    && self.state.edit_index.derived_by_para.contains_key(&b)
                    && !self.state.pending_invalidated.contains(&b)
                    && newly_invalidated.insert(b)
                {
                    let m = &self.state.edit_index.base_paras[b];
                    let prev_d = if self.state.all_derived_invalidated == DerivedInvalidation::LayoutOnly {
                        m.layout_derived_len_delta
                    } else {
                        0
                    };
                    next_len += m.derived_len_delta - prev_d;
                }
            }
        }

        // Pass 2: validate replacement text and compute exact XML updates + byte-length deltas.
        for (target, edit) in &targets {
            if edit.text.contains(['\t', '\n']) {
                return Err(err("unsupported-edit", "Run replacement cannot insert tabs or paragraph breaks."));
            }
            let escaped = escape_xml_text(&edit.text)?;
            match target {
                Target::Base { live_p_idx, node } => {
                    let b = node.base_para_idx;
                    let (start, end, full_xml) = if let Some(cs) = &node.cache_split {
                        let t_xml = format!("{}{}</{}>", cs.first_open_preserved, escaped, node.name);
                        (cs.run_start_tag_end, cs.run_end_tag_start, format!("{}{t_xml}{}", cs.prefix, cs.suffix))
                    } else {
                        let t_xml = match self.state.original_run_nodes.get(&edit.run_id) {
                            Some((orig_text, orig_xml)) if orig_text == &edit.text => orig_xml.clone(),
                            _ => format!("{}{}</{}>", preserve_space(&self.state.source[node.start..node.start_tag_end]), escaped, node.name),
                        };
                        (node.start, node.end, t_xml)
                    };
                    let cache_dp_len = if node.cache_split.is_some() {
                        self.state
                            .edit_index
                            .derived_by_para
                            .get(&b)
                            .and_then(|dps| dps.iter().find(|dp| dp.cache_split_run_id.as_deref() == Some(edit.run_id.as_str())))
                            .map(|dp| dp.replacement.len())
                    } else {
                        None
                    };
                    let derived_active = self.state.all_derived_invalidated != DerivedInvalidation::None
                        || self.state.pending_invalidated.contains(&b)
                        || newly_invalidated.contains(&b);
                    let prev_len = if let Some(existing) = self.state.pending_edits.get(&edit.run_id) {
                        existing.xml.len()
                    } else if derived_active
                        && let Some(dp_len) = cache_dp_len
                    {
                        dp_len
                    } else {
                        end - start
                    };
                    let remove_pending = if node.cache_split.is_some() {
                        edit.text == node.text
                    } else {
                        full_xml == self.state.source[start..end] || edit.text == node.text
                    };
                    let new_active_len = if remove_pending {
                        if let Some(dp_len) = cache_dp_len {
                            // While `b` is still invalidated, `dp.replacement` takes over;
                            // if `b` is un-invalidated in Pass 3, Pass 3 reverses `derived_len_delta`.
                            dp_len
                        } else {
                            end - start
                        }
                    } else {
                        full_xml.len()
                    };
                    next_len += new_active_len as isize - prev_len as isize;
                    if remove_pending {
                        pending_updates.insert(edit.run_id.clone(), None);
                    } else {
                        pending_updates.insert(edit.run_id.clone(), Some(PendingRunEdit { text: edit.text.clone(), xml: full_xml, start, end }));
                    }
                    resolved.push((*live_p_idx, node.run_index, edit.run_id.clone(), edit.text.clone(), false));
                }
                Target::Patched { live_p_idx, patch_key, slot, run_idx } => {
                    let pat_para = &self.state.structural_patches[patch_key].paragraphs[*slot];
                    let pat_run = &pat_para.runs[*run_idx];
                    let (ts, tse, te) = pat_run.t_range.expect("validated t_range");
                    let (new_t_xml, new_t_open_len) = if edit.text == pat_run.base_text {
                        let open_len = pat_run.base_t_xml.find('>').map_or(pat_run.base_t_xml.len(), |i| i + 1);
                        (pat_run.base_t_xml.clone(), open_len)
                    } else {
                        let opening = preserve_space(&pat_para.xml[ts..tse]);
                        let open_len = opening.len();
                        (format!("{opening}{escaped}</{}>", pat_run.t_name), open_len)
                    };
                    next_len += new_t_xml.len() as isize - (te - ts) as isize;
                    patched_updates.push(PatchedRunUpdate {
                        patch_key: *patch_key,
                        slot: *slot,
                        run_idx: *run_idx,
                        new_t_xml,
                        new_t_open_len,
                    });
                    resolved.push((*live_p_idx, *run_idx, edit.run_id.clone(), edit.text.clone(), true));
                }
            }
        }

        // Pass 3: confirm un-invalidation of any candidate base paragraph whose runs
        // have ALL returned to their base text (zero remaining pending edits in that paragraph).
        let mut confirmed_uninvalidate: BTreeSet<usize> = BTreeSet::new();
        for b in uninvalidate_candidates {
            let meta = &self.state.edit_index.base_paras[b];
            let has_remaining_pending = self.state.pending_edits.iter().any(|(rid, pe)| {
                pe.start >= meta.start
                    && pe.end <= meta.end
                    && !matches!(pending_updates.get(rid), Some(None))
            }) || pending_updates.values().any(|opt| {
                opt.as_ref().is_some_and(|pe| pe.start >= meta.start && pe.end <= meta.end)
            });
            if !has_remaining_pending {
                confirmed_uninvalidate.insert(b);
                let remaining_d = if self.state.all_derived_invalidated == DerivedInvalidation::LayoutOnly {
                    meta.layout_derived_len_delta
                } else {
                    0
                };
                next_len -= meta.derived_len_delta - remaining_d;
            }
        }

        if next_len < 0 || (next_len as usize) > self.state.limits.max_entry_bytes {
            return Err(err("edit-limit", "Text edits exceed the document-part size limit."));
        }
        Ok(Some(PreparedTextEdits {
            newly_invalidated,
            uninvalidate: confirmed_uninvalidate,
            pending_updates,
            patched_updates,
            next_materialized_len: next_len as usize,
            resolved,
        }))
    }

    fn commit_text_edits(&mut self, prepared: PreparedTextEdits, next_revision: u64) -> DocxTextPatch {
        let previous_revision = self.doc.revision;
        let newly_invalidated: Vec<usize> = prepared.newly_invalidated.iter().copied().collect();
        self.state.pending_invalidated.extend(prepared.newly_invalidated);
        for b in &prepared.uninvalidate {
            self.state.pending_invalidated.remove(b);
        }
        for (run_id, entry) in prepared.pending_updates {
            match entry {
                Some(pending) => {
                    self.state.pending_edits.insert(run_id, pending);
                }
                None => {
                    self.state.pending_edits.remove(&run_id);
                }
            }
        }

        // Apply in-place `<w:t>` XML updates to any touched `PatchedParagraph`s.
        // Sort descending by `run_idx` within each `(patch_key, slot)` so earlier
        // runs' byte ranges stay untouched as later runs splice.
        let mut patched_updates = prepared.patched_updates;
        patched_updates.sort_by_key(|a| (a.patch_key, a.slot, std::cmp::Reverse(a.run_idx)));
        for upd in patched_updates {
            let sp = self.state.structural_patches.get_mut(&upd.patch_key).expect("patch exists");
            let pat_para = &mut sp.paragraphs[upd.slot];
            let (ts, _, te) = pat_para.runs[upd.run_idx].t_range.expect("t_range");
            let delta = upd.new_t_xml.len() as isize - (te - ts) as isize;
            pat_para.xml.replace_range(ts..te, &upd.new_t_xml);
            let run = &mut pat_para.runs[upd.run_idx];
            run.end = (run.end as isize + delta) as usize;
            run.t_range = Some((ts, ts + upd.new_t_open_len, ts + upd.new_t_xml.len()));
            if let Some((a, b)) = run.rpr_range
                && a >= te
            {
                run.rpr_range = Some(((a as isize + delta) as usize, (b as isize + delta) as usize));
            }
            for later in &mut pat_para.runs[upd.run_idx + 1..] {
                later.start = (later.start as isize + delta) as usize;
                later.end = (later.end as isize + delta) as usize;
                later.start_tag_end = (later.start_tag_end as isize + delta) as usize;
                later.rpr_range = later.rpr_range.map(|(a, b)| ((a as isize + delta) as usize, (b as isize + delta) as usize));
                later.t_range = later.t_range.map(|(a, b, c)| ((a as isize + delta) as usize, (b as isize + delta) as usize, (c as isize + delta) as usize));
            }
            sp.xml_len = (sp.xml_len as isize + delta) as usize;
        }
        self.state.materialized_len = prepared.next_materialized_len;

        let edit_index = Arc::clone(&self.state.edit_index);
        type ResolvedRunEdit = (usize, String, Option<RunFontRule>, Vec<bool>);
        let mut by_para: BTreeMap<usize, Vec<ResolvedRunEdit>> = BTreeMap::new();
        let mut inverse: Vec<TextEdit> = Vec::with_capacity(prepared.resolved.len());
        for (p_idx, r_idx, run_id, new_text, is_patched) in prepared.resolved {
            let old_text = &self.doc.paragraphs[p_idx].runs[r_idx].text;
            if *old_text != new_text {
                let (font_rule, break_after) = if is_patched {
                    let &(pk, slot, r) = &self.state.patched_run_locs[&run_id];
                    (self.state.structural_patches[&pk].paragraphs[slot].runs[r].font_rule.clone(), Vec::new())
                } else {
                    let node = &edit_index.run_nodes[&run_id];
                    (node.font_rule.clone(), node.break_after_text.clone())
                };
                inverse.push(TextEdit { run_id, text: old_text.clone() });
                by_para.entry(p_idx).or_default().push((r_idx, new_text, font_rule, break_after));
            }
        }
        let changed_paragraphs: Vec<usize> = by_para.keys().copied().collect();
        let single_para_old_lens = if changed_paragraphs.len() == 1 {
            let p_idx = changed_paragraphs[0];
            let p = &self.doc.paragraphs[p_idx];
            Some((p_idx, p.text.len(), p.original_text.as_deref().map_or(0, str::len)))
        } else {
            None
        };

        let mut word_delta: isize = 0;
        let mut utf16_delta: isize = 0;
        for (p_idx, run_edits) in by_para {
            let p = &mut self.doc.paragraphs[p_idx];
            let p_id = p.id.clone();
            let old_words = p.text.split_whitespace().count() as isize;
            let old_utf16 = p.text.encode_utf16().count() as isize;
            for (r_idx, new_text, font_rule, break_after_text) in run_edits {
                let run = &mut p.runs[r_idx];
                let delta = new_text.len() as isize - run.text.len() as isize;
                let resolved_font = font_rule.as_ref().and_then(|rule| rule.resolve(&new_text));
                run.text = new_text.clone();
                if let Some(resolved) = &mut run.resolved_style {
                    resolved.font_family = resolved_font.clone();
                }
                if !run.page_breaks.is_empty() && delta != 0 {
                    for (pb, &after) in run.page_breaks.iter_mut().zip(&break_after_text) {
                        if after {
                            pb.offset = (pb.offset as isize + delta) as usize;
                        }
                    }
                }
                if let Some(orig_runs) = &mut p.original_runs
                    && let Some(orig_run) = orig_runs.get_mut(r_idx)
                {
                    orig_run.text = new_text;
                    if let Some(resolved) = &mut orig_run.resolved_style {
                        resolved.font_family = resolved_font;
                    }
                    if !orig_run.page_breaks.is_empty() && delta != 0 {
                        for (pb, &after) in orig_run.page_breaks.iter_mut().zip(&break_after_text) {
                            if after {
                                pb.offset = (pb.offset as isize + delta) as usize;
                            }
                        }
                    }
                }
            }
            p.text = if p.runs.len() == 1 {
                p.runs[0].text.clone()
            } else {
                p.runs.iter().map(|r| r.text.as_str()).collect()
            };
            if p.original_runs.is_some() {
                p.original_text = Some(p.text.clone());
            }
            word_delta += p.text.split_whitespace().count() as isize - old_words;
            utf16_delta += p.text.encode_utf16().count() as isize - old_utf16;

            if let Some(img_entries) = edit_index.inline_images_by_para.get(&p_id) {
                for &(img_idx, run_idx) in img_entries {
                    let offset: usize = p.runs[..run_idx].iter().map(|r| r.text.len()).sum();
                    if let Some(pic) = self.doc.images.get_mut(img_idx) {
                        pic.inline_offset = Some(offset);
                    }
                }
            }
            if let Some(marks) = edit_index.notes_by_para.get(&p_id) {
                for &note_idx in marks {
                    if let Some(mark) = &mut self.doc.notes[note_idx].reference {
                        mark.offset = p.runs.iter().take_while(|r| r.id != mark.run_id).map(|r| r.text.len()).sum();
                    }
                }
            }
            if let Some(pb_indices) = edit_index.page_breaks_by_para.get(&p_id) {
                let mut run_offset = 0usize;
                for run in &p.runs {
                    for rpb in &run.page_breaks {
                        if let Some(&pb_idx) = pb_indices.iter().find(|&&i| self.doc.page_breaks[i].id == rpb.id) {
                            self.doc.page_breaks[pb_idx].offset = run_offset + rpb.offset;
                        }
                    }
                    run_offset += run.text.len();
                }
            }
            if let Some(link_indices) = edit_index.hyperlinks_by_para.get(&p_id) {
                for &link_idx in link_indices {
                    let link = &mut self.doc.hyperlinks[link_idx];
                    let mut text = String::new();
                    for rid in &link.run_ids {
                        if let Some(run) = p.runs.iter().find(|r| &r.id == rid) {
                            text.push_str(&run.text);
                        }
                    }
                    link.text = text;
                }
            }
        }

        if let Some((p_idx, old_len, old_orig_len)) = single_para_old_lens {
            let start: usize = self.doc.paragraphs[..p_idx].iter().map(|p| p.text.len() + 1).sum();
            let new_p_text = &self.doc.paragraphs[p_idx].text;
            self.doc.text.replace_range(start..start + old_len, new_p_text);
            if let Some(orig) = &mut self.doc.original_text {
                let orig_start: usize = self.doc.paragraphs[..p_idx].iter().map(|p| p.original_text.as_deref().map_or(0, str::len) + 1).sum();
                let new_orig_text = self.doc.paragraphs[p_idx].original_text.as_deref().unwrap_or("");
                orig.replace_range(orig_start..orig_start + old_orig_len, new_orig_text);
            }
        } else if !changed_paragraphs.is_empty() {
            self.doc.text = self.doc.paragraphs.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n");
            if self.doc.original_text.is_some() {
                self.doc.original_text = Some(self.doc.paragraphs.iter().map(|p| p.original_text.as_deref().unwrap_or("")).collect::<Vec<_>>().join("\n"));
            }
        }

        self.doc.revision = next_revision;
        self.doc.modified = self.state.modified();
        DocxTextPatch { inverse, newly_invalidated, previous_revision, changed_paragraphs, word_delta, utf16_delta }
    }

    /// Apply run text edits in place without cloning the document or reparsing XML.
    /// Returns `Ok(None)` if every edit is a no-op; on error the document is unchanged.
    pub fn replace_text_in_place(&mut self, edits: &[TextEdit]) -> Result<Option<DocxTextPatch>> {
        let Some(prepared) = self.prepare_text_edits(edits, &[])? else { return Ok(None) };
        let next_revision = self.doc.revision + 1;
        Ok(Some(self.commit_text_edits(prepared, next_revision)))
    }

    /// Apply inverse run text edits in place during undo/redo, restoring `target_revision`.
    pub fn restore_text_in_place(&mut self, edits: &[TextEdit], target_revision: u64) -> Result<Option<DocxTextPatch>> {
        self.restore_text_patch_in_place(edits, &[], target_revision)
    }

    /// Apply inverse run text edits in place during undo/redo, restoring
    /// `target_revision` and un-invalidating any base paragraphs in `uninvalidate`
    /// whose runs have returned to their base text.
    pub fn restore_text_patch_in_place(
        &mut self,
        edits: &[TextEdit],
        uninvalidate: &[usize],
        target_revision: u64,
    ) -> Result<Option<DocxTextPatch>> {
        let Some(prepared) = self.prepare_text_edits(edits, uninvalidate)? else { return Ok(None) };
        Ok(Some(self.commit_text_edits(prepared, target_revision)))
    }

    /// Approximate heap bytes retained by a snapshot of this document, used for
    /// bounded undo-history memory accounting.
    pub fn approx_bytes(&self) -> usize {
        self.approx_bytes_dedup(&mut HashSet::new())
    }

    /// Approximate heap bytes uniquely owned by this snapshot plus any `Arc`-shared
    /// backing allocations (`source`, `original_source`, `original`, `entries`,
    /// `identities`, `edit_index`, `original_run_nodes`) not yet recorded in `seen`.
    pub fn approx_bytes_dedup(&self, seen: &mut HashSet<usize>) -> usize {
        let mut bytes = std::mem::size_of::<Self>()
            + self.doc.text.len()
            + self.doc.original_text.as_ref().map_or(0, String::len)
            + self.doc.paragraphs.len() * std::mem::size_of::<Paragraph>()
            + self.doc.blocks.len() * std::mem::size_of::<Block>()
            + self.doc.tables.len() * std::mem::size_of::<Table>()
            + std::mem::size_of_val(self.doc.pages.sections.as_slice())
            + self.state.live_origins.len() * std::mem::size_of::<LiveOrigin>()
            + self.state.patched_run_locs.len() * (std::mem::size_of::<String>() + 24);
        for p in &self.doc.paragraphs {
            bytes += p.id.len()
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
        for (name, data) in self.state.part_overrides.iter() {
            bytes += name.len() + data.len();
        }
        for pe in self.state.pending_edits.values() {
            bytes += pe.text.len() + pe.xml.len() + std::mem::size_of::<PendingRunEdit>();
        }
        for sp in self.state.structural_patches.values() {
            bytes += sp.xml_len + sp.paragraphs.len() * std::mem::size_of::<PatchedParagraph>();
        }
        if seen.insert(Arc::as_ptr(&self.state.source) as usize) {
            bytes += self.state.source.len();
        }
        if seen.insert(Arc::as_ptr(&self.state.original_source) as usize) {
            bytes += self.state.original_source.len();
        }
        if seen.insert(Arc::as_ptr(&self.state.original) as usize) {
            bytes += self.state.original.len();
        }
        if seen.insert(Arc::as_ptr(&self.state.entries) as usize) {
            bytes += self.state.entries.iter().map(|e| e.name.len() + e.data.len() + std::mem::size_of::<ZipEntry>()).sum::<usize>();
        }
        if seen.insert(Arc::as_ptr(&self.state.identities) as usize) {
            bytes += self.state.identities.len() * (std::mem::size_of::<usize>() + std::mem::size_of::<String>() + 12);
        }
        if seen.insert(Arc::as_ptr(&self.state.edit_index) as usize) {
            let ei = &self.state.edit_index;
            bytes += ei.run_nodes.len() * (std::mem::size_of::<String>() + std::mem::size_of::<TextNode>() + 16)
                + ei.base_paras.len() * std::mem::size_of::<BaseParaMeta>();
        }
        if seen.insert(Arc::as_ptr(&self.state.original_run_nodes) as usize) {
            bytes += self.state.original_run_nodes.len() * (std::mem::size_of::<String>() * 3 + 32);
        }
        bytes
    }
}

/// Edits are atomic, snapshot-local and only target supported run ids.
pub fn replace_docx_text(document: &DocxDocument, edits: &[TextEdit]) -> Result<DocxDocument> {
    let Some(prepared) = document.prepare_text_edits(edits, &[])? else {
        return Ok(document.clone());
    };
    let mut next = document.clone();
    next.commit_text_edits(prepared, document.revision + 1);
    Ok(next)
}

/// The document and caret after a range edit.
#[derive(Clone, Debug)]
pub struct RangeEdit {
    pub document: DocxDocument,
    pub selection: TextRange,
}

/// Atomic source-preserving split, join or range replacement with a mapped caret.
pub fn replace_docx_range(document: &DocxDocument, range: &TextRange, text: &str) -> Result<RangeEdit> {
    require_editable(document)?;
    if utf16_len(text) > 200_000 || text.contains(['\r', '\t']) {
        return Err(err("invalid-edit", "Range replacement requires LF-normalized text without tabs."));
    }
    escape_xml_text(text)?;
    let (start, end) = structure::normalize_docx_range(&document.paragraphs, range)?;
    let first = document.paragraphs.iter().position(|p| p.id == start.paragraph_id).unwrap();
    let last = document.paragraphs.iter().position(|p| p.id == end.paragraph_id).unwrap();
    let count = last + 1 - first;
    let selected: Vec<&str> = document.paragraphs[first..=last]
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let a = if i == 0 { start.offset } else { 0 };
            let b = if i == count - 1 { end.offset } else { p.text.len() };
            &p.text[a..b.max(a)]
        })
        .collect();
    if selected.join("\n") == text {
        return Ok(RangeEdit { document: document.clone(), selection: TextRange { anchor: end.clone(), focus: end } });
    }
    let materialized = document.state.materialize()?;
    let prepared = invalidate_docx_derived(&materialized, true, None)?;
    let result = structure::replace_docx_source_range(&prepared, &start, &end, text)?;
    if result.state.source.len() > prepared.limits.max_entry_bytes {
        return Err(err("edit-limit", "Range edit exceeds the document-part size limit."));
    }
    let candidate = result.state;
    if let Some(u) = unsupported_markup(&candidate)? {
        return Err(err("unsupported-edit", &format!("Range edit produced unsupported markup: {u}.")));
    }
    let next = snapshot(candidate, document.diagnostics.clone(), document.metadata.clone(), document.revision + 1)?;
    let position = TextPosition { paragraph_id: result.paragraph_id, offset: result.offset };
    Ok(RangeEdit { document: next, selection: TextRange { anchor: position.clone(), focus: position } })
}

fn find_paragraph<'a>(state: &State, root: &'a XmlElement, id: &str) -> Option<&'a XmlElement> {
    xml_descendants(root).into_iter().find(|n| is_word(n, "p") && state.identities.get(&n.start).is_some_and(|x| x == id))
}

/// Atomic rich operations; input snapshots remain usable as undo history.
pub fn apply_docx_operations(document: &DocxDocument, operations: &[Operation]) -> Result<DocxDocument> {
    require_editable(document)?;
    if operations.len() > 1000 {
        return Err(err("invalid-edit", "Invalid operation batch."));
    }
    let limits = document.state.limits;
    let mut next = document.state.materialize()?;
    for operation in operations {
        let before = next.clone();
        let name = operation.name();
        let text_change = ["replace-paragraph", "delete-paragraph", "insert-paragraph", "insert-table", "delete-table", "track-paragraph-text", "accept-revision", "reject-revision", "accept-all-revisions", "reject-all-revisions"].contains(&name);
        next = invalidate_docx_derived(&next, text_change, None)?;
        let prepared_source = next.source.clone();
        let paragraph_id = match operation {
            Operation::ReplaceParagraph { paragraph_id, .. } | Operation::DeleteParagraph { paragraph_id } | Operation::TrackParagraphText { paragraph_id, .. } | Operation::FormatRange { paragraph_id, .. } => Some(paragraph_id.as_str()),
            _ => None,
        };
        if matches!(operation, Operation::ReplaceParagraph { .. } | Operation::DeleteParagraph { .. } | Operation::TrackParagraphText { .. }) {
            let root = parse_xml(&next.source)?;
            if let Some(paragraph) = find_paragraph(&next, &root, paragraph_id.unwrap())
                && (scan_docx_fields(&root).paragraphs.contains(&paragraph.start) || inline_words(paragraph).iter().any(|n| OPAQUE_INLINE.contains(&n.local_name.as_str())))
            {
                return Err(err("unsupported-inline-content", "Remove hyperlinks, bookmarks, fields, tabs, line breaks, horizontal rules and explicit page breaks before replacing, deleting or tracking all paragraph text."));
            }
        }
        if let Operation::InsertParagraph { after_paragraph_id: InsertAt::After(id), .. } = operation {
            let root = parse_xml(&next.source)?;
            if let Some(paragraph) = find_paragraph(&next, &root, id)
                && scan_docx_fields(&root).open_after.contains(&paragraph.start)
            {
                return Err(err("unsupported-inline-content", "Paragraphs cannot be inserted inside a field result such as a table of contents."));
            }
        }
        if let Operation::DeleteTable { table_id } = operation {
            let root = parse_xml(&next.source)?;
            if let Some(table) = xml_descendants(&root).into_iter().find(|n| is_word(n, "tbl") && next.identities.get(&n.start) == Some(table_id))
                && inline_words(table).iter().any(|n| ["hyperlink", "br", "bookmarkStart", "bookmarkEnd", "fldChar", "instrText"].contains(&n.local_name.as_str()))
            {
                return Err(err("unsupported-inline-content", "Remove table hyperlinks, bookmarks, fields and explicit page breaks before deleting the table."));
            }
        }
        let pending = inspect_docx_revisions(&next)?.ranges;
        let resolves = ["track-paragraph-text", "accept-revision", "reject-revision", "accept-all-revisions", "reject-all-revisions"].contains(&name);
        if !resolves && !pending.is_empty() {
            if matches!(operation, Operation::AddComment { .. } | Operation::DeleteComment { .. }) {
                return Err(err("unsupported-revision", "Resolve text revisions before changing comment annotations."));
            }
            if matches!(operation, Operation::ReplaceParagraph { .. } | Operation::DeleteParagraph { .. } | Operation::FormatRange { .. }) && pending.iter().any(|r| Some(r.revision.paragraph_id.as_str()) == paragraph_id) {
                return Err(err("unsupported-revision", "Resolve paragraph revisions before an untracked replacement, deletion or inline format edit."));
            }
            if let Operation::FormatRun { run_id, .. } = operation {
                let root = parse_xml(&next.source)?;
                if let Some(run) = xml_descendants(&root).into_iter().find(|n| is_word(n, "r") && next.identities.get(&n.start) == Some(run_id))
                    && pending.iter().any(|r| run.start > r.paragraph_start && run.end < r.paragraph_end)
                {
                    return Err(err("unsupported-revision", "Resolve paragraph revisions before changing run formatting."));
                }
            }
            if let Operation::DeleteTable { table_id } = operation {
                let root = parse_xml(&next.source)?;
                if let Some(table) = xml_descendants(&root).into_iter().find(|n| is_word(n, "tbl") && next.identities.get(&n.start) == Some(table_id))
                    && pending.iter().any(|r| r.paragraph_start > table.start && r.paragraph_end < table.end)
                {
                    return Err(err("unsupported-revision", "Resolve table text revisions before deleting the table."));
                }
            }
        }
        if let Operation::FormatParagraph { format: ParagraphFormat { style_id: Some(Some(id)), .. }, .. } = operation {
            next = ensure_docx_named_style(&next, id)?;
        }
        next = match operation {
            _ if resolves => apply_docx_revision_operation(&next, operation)?,
            Operation::AddComment { .. } | Operation::DeleteComment { .. } => apply_docx_comment_operation(&next, operation)?,
            Operation::SetList { paragraph_id, kind } => set_docx_list(&next, paragraph_id, *kind)?,
            Operation::InsertImage(input) => insert_docx_image(&next, input)?,
            Operation::DeleteImage { image_id } => delete_docx_image(&next, image_id)?,
            Operation::FormatRange { paragraph_id, start, end, style } => format_docx_text_range(&next, paragraph_id, *start, *end, style)?,
            Operation::SetHyperlink { paragraph_id, start, end, target } => set_docx_hyperlink(&next, paragraph_id, *start, *end, target)?,
            Operation::UpdateHyperlink { hyperlink_id, target } => update_docx_hyperlink(&next, hyperlink_id, target)?,
            Operation::RemoveHyperlink { hyperlink_id } => remove_docx_hyperlink(&next, hyperlink_id)?,
            Operation::InsertPageBreak { paragraph_id, offset } => insert_docx_page_break(&next, paragraph_id, *offset)?,
            Operation::RemovePageBreak { page_break_id } => remove_docx_page_break(&next, page_break_id)?,
            _ => apply_docx_xml_operation(&next, operation)?,
        };
        // No mutation means no invalidation of the original analysis caches.
        if next.source == prepared_source && next.part_overrides == before.part_overrides && next.deleted_parts == before.deleted_parts {
            next = before;
        }
        if next.source.len() > limits.max_entry_bytes {
            return Err(err("edit-limit", "Document edits exceed the part size limit."));
        }
        if next.part_overrides.iter().any(|(_, d)| d.len() > limits.max_entry_bytes) {
            return Err(err("edit-limit", "Document part edits exceed the size limit."));
        }
        if let Some(p) = inspect_docx_images(&next)?.problem {
            return Err(err("unsupported-image", p));
        }
        if let Some(p) = inspect_docx_hyperlinks(&mut next)?.problem {
            return Err(err("unsupported-hyperlink", p));
        }
        if let Some(p) = inspect_docx_page_breaks(&mut next)?.problem {
            return Err(err("unsupported-page-break", p));
        }
        if let Some(u) = unsupported_markup(&next)? {
            return Err(err("unsupported-edit", &format!("Operation produced unsupported markup: {u}.")));
        }
        if let Some(p) = inspect_docx_revisions(&next)?.problem {
            return Err(err("unsupported-revisions", p));
        }
        if let Some(p) = inspect_docx_comments(&project_docx_revision_view(&next, true)?)?.problem {
            return Err(err("unsupported-comments", p));
        }
    }
    snapshot(next, document.diagnostics.clone(), document.metadata.clone(), document.revision + 1)
}

/// Untouched (or reverted) snapshots return an owned byte-identical original.
pub fn export_docx(document: &DocxDocument) -> Result<Vec<u8>> {
    let state = &document.state;
    if !state.modified() {
        return Ok(state.original.to_vec());
    }
    if !document.can_edit {
        return Err(err("read-only", "Cannot export edits to an unsupported package."));
    }
    if state.pending_patches().iter().any(|p| state.locks.touched_by(p.start, p.end)) {
        return Err(locked_content());
    }
    let source = state.materialize_source();
    // Rewritten XML parts keep the byte encoding (and BOM) they arrived with.
    let encoding = |name: &str| state.encodings.get(name).copied().unwrap_or(XmlEncoding::Utf8);
    let entries: Vec<ZipEntry> = state
        .entries_out()
        .into_iter()
        .map(|part| {
            if part.name == state.main_part {
                ZipEntry { data: encode_docx_xml(&source, encoding(&part.name)), name: part.name }
            } else if state.encodings.contains_key(&part.name) && state.part_overrides.has(&part.name) {
                let text = String::from_utf8_lossy(&part.data).to_string();
                ZipEntry { data: encode_docx_xml(&text, encoding(&part.name)), name: part.name }
            } else {
                part
            }
        })
        .collect();
    let bytes = write_zip(&entries, state.limits)?;
    // Re-read output before releasing it; the same guarantees apply to output.
    open_docx(&bytes, state.limits)?;
    Ok(bytes)
}

/// The editable pictures and, when the file shows any other (a floating
/// one, a chart's), every picture Word would show.
fn shown_docx_images(state: &State) -> Result<Vec<InternalImage>> {
    let inspected = inspect_docx_images(state)?;
    let root = parse_xml(&state.source)?;
    if !shows_drawings(state, &root, &inspected) {
        return Ok(inspected.images);
    }
    drawing::display_pictures(state, &root, &inspected.images)
}

/// Whether a file's drawings are read for display (drawing.rs): when it
/// holds a picture outside the editable subset, or VML other than a plain
/// horizontal rule (a Word 2007 text box, picture or object). `snapshot` and
/// `shown_docx_images` follow this one rule, so the pictures' identities match.
fn shows_drawings(state: &State, root: &XmlElement, inspected: &ImageInspection) -> bool {
    inspected.problem.is_some()
        || xml_descendants(root).iter().any(|n| (is_word(n, "pict") && !is_horizontal_rule_pict(n)) || is_word(n, "object") || (is_word(n, "drawing") && state.locks.holds(n.start)))
}

/// An owned copy of a picture's bytes for the host to decode; never a remote URL.
pub fn get_docx_image_bytes(document: &DocxDocument, image_id: &str) -> Result<Vec<u8>> {
    let images = shown_docx_images(&document.state)?;
    let image = images.iter().find(|i| i.id == image_id).ok_or_else(|| err("invalid-image", "Unknown image identity."))?;
    Ok(docx_part(&document.state, &image.part_name).unwrap_or_default().to_vec())
}

/// A minimal interoperable package authored from the public OPC/WordML vocabulary.
pub fn create_docx(text: &str) -> Result<DocxDocument> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut paragraphs = String::new();
    for line in normalized.split('\n') {
        if line.contains('\t') {
            return Err(err("unsupported-edit", "New plain documents do not support tabs yet."));
        }
        paragraphs.push_str(&format!("<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>", escape_xml_text(line)?));
    }
    let parts = [
        ("[Content_Types].xml", format!("<Types xmlns=\"{CT}\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"{MAIN_TYPE}\"/></Types>")),
        ("_rels/.rels", format!("<Relationships xmlns=\"{REL}\"><Relationship Id=\"rId1\" Type=\"{R}/officeDocument\" Target=\"word/document.xml\"/></Relationships>")),
        ("word/document.xml", format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><w:document xmlns:w=\"{W}\"><w:body>{paragraphs}<w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>")),
    ];
    let entries: Vec<ZipEntry> = parts.into_iter().map(|(n, s)| ZipEntry::new(n, s)).collect();
    open_docx(&write_zip(&entries, DEFAULT_ZIP_LIMITS)?, DEFAULT_ZIP_LIMITS)
}

#[cfg(test)]
mod theme_tests;

#[cfg(test)]
impl State {
    /// A parts-only state for resolver unit tests (no main document parsing).
    pub(crate) fn parts_only(entries: Vec<ZipEntry>, main_part: &str) -> State {
        State {
            source: Arc::new(String::new()),
            identities: Arc::new(BTreeMap::new()),
            locks: Arc::default(),
            locked_content: Arc::default(),
            next_id: 0,
            entries: Arc::new(entries),
            main_part: main_part.into(),
            part_overrides: PartMap::default(),
            deleted_parts: BTreeSet::new(),
            next_image_id: None,
            next_revision_id: None,
            original: Arc::new(vec![]),
            original_source: Arc::new(String::new()),
            edit_index: Arc::new(EditIndex::default()),
            original_run_nodes: Arc::new(HashMap::new()),
            pending_edits: BTreeMap::new(),
            pending_invalidated: BTreeSet::new(),
            structural_patches: BTreeMap::new(),
            live_origins: Vec::new(),
            patched_run_locs: HashMap::new(),
            all_derived_invalidated: DerivedInvalidation::None,
            base_matches_original: true,
            materialized_len: 0,
            limits: DEFAULT_ZIP_LIMITS,
            encodings: Arc::new(HashMap::new()),
        }
    }
}
